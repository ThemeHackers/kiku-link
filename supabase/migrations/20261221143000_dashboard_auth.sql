-- KikuLink Dashboard authentication & strict RLS lockdown.
--
-- Target Supabase project: nkmtfozqyohlzzrqjzwt
--
-- What this migration does:
--   1. Adds `public.dashboard_admins` mapping simple usernames to Supabase Auth users.
--   2. Locks down `public.compat_matrix_rollup` and `public.compat_matrix_summary`:
--      revokes `anon` SELECT and allows SELECT ONLY for `authenticated` users who
--      appear in `public.dashboard_admins` with `active = true` (plus `service_role`).
--      Uses pure SECURITY INVOKER policies (no SECURITY DEFINER helpers).
--   3. Adds `public.check_dashboard_login_rate(...)` (service_role only) for atomic
--      per-IP / per-username failed-login rate limiting using HMAC-SHA256 buckets
--      in `public.compat_rate_limits` (never stores raw IP addresses).

begin;

-- ---------------------------------------------------------------------------
-- 1. Authorized dashboard administrators (username -> auth.users.id)
-- ---------------------------------------------------------------------------
create table if not exists public.dashboard_admins (
    user_id uuid primary key references auth.users(id) on delete cascade,
    username text not null check (username ~ '^[a-zA-Z0-9._-]{3,40}$'),
    username_lower text generated always as (lower(username)) stored,
    active boolean not null default true,
    created_at timestamptz not null default now()
);

create unique index if not exists dashboard_admins_username_lower_uidx
    on public.dashboard_admins (username_lower);

alter table public.dashboard_admins enable row level security;
revoke all on table public.dashboard_admins from public, anon, authenticated;
grant select on table public.dashboard_admins to authenticated;
grant select, insert, update, delete on table public.dashboard_admins to service_role;

drop policy if exists "dashboard_admins_self_read" on public.dashboard_admins;
create policy "dashboard_admins_self_read"
    on public.dashboard_admins
    for select
    to authenticated
    using (user_id = (select auth.uid()));

-- ---------------------------------------------------------------------------
-- 2. Lock down compatibility matrix rollup & summary view to dashboard admins
-- ---------------------------------------------------------------------------
revoke all on table public.compat_matrix_rollup from public, anon, authenticated;
grant select on table public.compat_matrix_rollup to authenticated;
grant select, insert, update, delete on table public.compat_matrix_rollup to service_role;

drop policy if exists "compat_matrix_rollup_public_read" on public.compat_matrix_rollup;
drop policy if exists "compat_matrix_rollup_admin_read" on public.compat_matrix_rollup;
create policy "compat_matrix_rollup_admin_read"
    on public.compat_matrix_rollup
    for select
    to authenticated
    using (
        exists (
            select 1
            from public.dashboard_admins as a
            where a.user_id = (select auth.uid())
              and a.active = true
        )
    );

revoke all on public.compat_matrix_summary from public, anon;
grant select on public.compat_matrix_summary to authenticated, service_role;

-- ---------------------------------------------------------------------------
-- 3. Atomic login rate-limit RPC (service_role only; SECURITY INVOKER)
--    p_mode: 'check' (peek only), 'fail' (increment), 'reset' (delete bucket)
-- ---------------------------------------------------------------------------
create or replace function public.check_dashboard_login_rate(
    p_bucket text,
    p_limit integer,
    p_window_seconds integer,
    p_mode text default 'check'
)
returns jsonb
language plpgsql
security invoker
set search_path = ''
as $$
declare
    v_now timestamptz := now();
    v_window interval := make_interval(secs => greatest(coalesce(p_window_seconds, 900), 1));
    v_max integer := greatest(coalesce(p_limit, 5), 1);
    v_row public.compat_rate_limits%rowtype;
    v_retry integer := 0;
begin
    if p_bucket is null or char_length(p_bucket) < 16 or char_length(p_bucket) > 128 then
        raise exception 'invalid rate bucket';
    end if;

    if p_mode = 'reset' then
        delete from public.compat_rate_limits where bucket_key = p_bucket;
        return jsonb_build_object('blocked', false, 'hits', 0, 'retry_after', 0);
    end if;

    if p_mode = 'fail' then
        insert into public.compat_rate_limits (bucket_key, window_start, hits)
        values (p_bucket, v_now, 1)
        on conflict (bucket_key) do update
            set window_start = case
                    when public.compat_rate_limits.window_start + v_window <= v_now
                        then v_now
                    else public.compat_rate_limits.window_start
                end,
                hits = case
                    when public.compat_rate_limits.window_start + v_window <= v_now
                        then 1
                    else public.compat_rate_limits.hits + 1
                end
        returning * into v_row;

        if v_row.hits >= v_max then
            v_retry := greatest(1, ceil(extract(epoch from ((v_row.window_start + v_window) - v_now)))::integer);
            return jsonb_build_object('blocked', true, 'hits', v_row.hits, 'retry_after', v_retry);
        end if;
        return jsonb_build_object('blocked', false, 'hits', v_row.hits, 'retry_after', 0);
    end if;

    if p_mode = 'check' then
        select * into v_row from public.compat_rate_limits where bucket_key = p_bucket;
        if not found or v_row.window_start + v_window <= v_now then
            return jsonb_build_object('blocked', false, 'hits', 0, 'retry_after', 0);
        end if;
        if v_row.hits >= v_max then
            v_retry := greatest(1, ceil(extract(epoch from ((v_row.window_start + v_window) - v_now)))::integer);
            return jsonb_build_object('blocked', true, 'hits', v_row.hits, 'retry_after', v_retry);
        end if;
        return jsonb_build_object('blocked', false, 'hits', v_row.hits, 'retry_after', 0);
    end if;

    raise exception 'invalid rate mode: %', p_mode;
end;
$$;

revoke all on function public.check_dashboard_login_rate(text, integer, integer, text) from public, anon, authenticated;
grant execute on function public.check_dashboard_login_rate(text, integer, integer, text) to service_role;

commit;
