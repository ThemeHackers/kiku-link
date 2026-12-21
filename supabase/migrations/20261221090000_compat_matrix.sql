-- KikuLink Hardware & Codec Compatibility Matrix (opt-in, zero PII).
--
-- Target Supabase project: nkmtfozqyohlzzrqjzwt
--
-- Privacy guarantees:
--   - No user accounts, emails, usernames, SIDs, computer names, or paths.
--   - No full Bluetooth MAC addresses (only optional 3-byte OUI, e.g. "AA:BB:CC").
--   - No raw IP addresses (only keyed HMAC-SHA256 buckets for rate limiting / dedup).
--   - No pairing keys, link keys, audio content, API keys, or custom profile names.
--
-- Security model:
--   - RLS is enabled on every table in `public`.
--   - `anon` and `authenticated` have NO direct access to raw reports or rate limits.
--   - `anon` and `authenticated` have READ-ONLY access to the aggregated matrix
--     (`public.compat_matrix_rollup` and `public.compat_matrix_summary`).
--   - `public.submit_compat_report(...)` and `public.prune_compat_data(...)` are
--     SECURITY INVOKER with `search_path = ''`, revoked from PUBLIC/anon/authenticated,
--     and granted ONLY to `service_role` (called by the `submit-compat` Edge Function).

begin;

create extension if not exists pgcrypto;

-- ---------------------------------------------------------------------------
-- 1. Raw opt-in compatibility observations (retained temporarily; private)
-- ---------------------------------------------------------------------------
create table if not exists public.compat_reports (
    id uuid primary key default gen_random_uuid(),
    created_at timestamptz not null default now(),
    day_bucket date not null default (now() at time zone 'utc')::date,
    dedup_hash text,

    -- App / OS metadata
    app_version text not null check (app_version ~ '^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$'),
    arch text not null check (arch in ('x64', 'arm64', 'other')),
    channel text not null check (channel in ('stable', 'beta', 'alpha', 'dev')),
    install_mode text not null check (install_mode in ('installer', 'portable', 'service', 'unknown')),
    windows_build integer not null check (windows_build >= 0 and windows_build <= 200000),

    -- Adapter metadata (never serial number or adapter BD_ADDR)
    adapter_vid text not null check (adapter_vid ~ '^[0-9A-F]{4}$'),
    adapter_pid text not null check (adapter_pid ~ '^[0-9A-F]{4}$'),
    adapter_vendor text not null check (char_length(adapter_vendor) between 1 and 40),
    adapter_chip text check (adapter_chip is null or char_length(adapter_chip) between 1 and 64),
    adapter_bt_version text check (adapter_bt_version is null or char_length(adapter_bt_version) between 1 and 16),
    adapter_le_audio boolean,
    adapter_driver text not null check (adapter_driver in ('winusb', 'own_driver', 'bluetooth', 'other', 'none', 'unknown')),
    adapter_fw_status text not null check (
        adapter_fw_status in ('present', 'from_driver', 'missing', 'invalid', 'rom', 'not_needed', 'unknown')
    ),

    -- Headphone / speaker metadata (OUI + scrubbed model only)
    device_oui text not null default '' check (device_oui ~ '^([0-9A-F]{2}:[0-9A-F]{2}:[0-9A-F]{2})?$'),
    device_model text not null default '' check (char_length(device_model) <= 80),
    device_vendor text check (device_vendor is null or char_length(device_vendor) between 1 and 40),

    -- Codec negotiation & outcome
    le_mode text not null check (le_mode in ('classic', 'le', 'both', 'asha', 'unknown')),
    transport text not null check (transport in ('a2dp', 'le_audio', 'asha', 'unknown')),
    multi_adapter boolean not null default false,
    offered_codecs text[] not null default '{}' check (cardinality(offered_codecs) <= 24),
    requested_codec text check (requested_codec is null or char_length(requested_codec) between 1 and 24),
    selected_codec text check (selected_codec is null or char_length(selected_codec) between 1 and 24),
    fallback_occurred boolean not null default false,
    sample_rate_hz integer check (sample_rate_hz is null or (sample_rate_hz >= 8000 and sample_rate_hz <= 384000)),
    bit_depth integer check (bit_depth is null or (bit_depth >= 8 and bit_depth <= 32)),
    bitrate_kbps integer check (bitrate_kbps is null or (bitrate_kbps >= 0 and bitrate_kbps <= 4000)),
    abr boolean,
    low_latency boolean,
    outcome text not null check (outcome in ('connected', 'fallback', 'failed')),
    error_code text check (error_code is null or char_length(error_code) between 1 and 80),
    codec_stop_kind text check (
        codec_stop_kind is null or codec_stop_kind in ('unsupported', 'settings_unsupported', 'in_use', 'refused')
    )
);

create unique index if not exists compat_reports_day_dedup_uidx
    on public.compat_reports (day_bucket, dedup_hash)
    where dedup_hash is not null;

create index if not exists compat_reports_created_at_idx
    on public.compat_reports (created_at desc);

create index if not exists compat_reports_adapter_device_idx
    on public.compat_reports (adapter_vid, adapter_pid, device_oui);

create index if not exists compat_reports_codec_outcome_idx
    on public.compat_reports (selected_codec, outcome);

alter table public.compat_reports enable row level security;
revoke all on table public.compat_reports from public, anon, authenticated;
grant select, insert, delete on table public.compat_reports to service_role;

-- ---------------------------------------------------------------------------
-- 2. Rate-limit buckets (keyed HMAC-SHA256 only; private)
-- ---------------------------------------------------------------------------
create table if not exists public.compat_rate_limits (
    bucket_key text primary key check (char_length(bucket_key) between 16 and 128),
    window_start timestamptz not null default now(),
    hits integer not null check (hits >= 1)
);

create index if not exists compat_rate_limits_window_idx
    on public.compat_rate_limits (window_start);

alter table public.compat_rate_limits enable row level security;
revoke all on table public.compat_rate_limits from public, anon, authenticated;
grant select, insert, update, delete on table public.compat_rate_limits to service_role;

-- ---------------------------------------------------------------------------
-- 3. Aggregated compatibility matrix (public read-only, zero per-event PII)
-- ---------------------------------------------------------------------------
create table if not exists public.compat_matrix_rollup (
    adapter_vid text not null check (adapter_vid ~ '^[0-9A-F]{4}$'),
    adapter_pid text not null check (adapter_pid ~ '^[0-9A-F]{4}$'),
    adapter_vendor text not null,
    adapter_chip text not null default '',
    device_oui text not null default '',
    device_model text not null default '',
    transport text not null,
    codec text not null default '',
    sample_rate_hz integer not null default 0,
    bit_depth integer not null default 0,
    connected_count bigint not null default 0 check (connected_count >= 0),
    fallback_count bigint not null default 0 check (fallback_count >= 0),
    failed_count bigint not null default 0 check (failed_count >= 0),
    last_app_version text not null,
    first_seen_at timestamptz not null default now(),
    last_seen_at timestamptz not null default now(),
    primary key (
        adapter_vid,
        adapter_pid,
        adapter_vendor,
        adapter_chip,
        device_oui,
        device_model,
        transport,
        codec,
        sample_rate_hz,
        bit_depth
    )
);

create index if not exists compat_matrix_rollup_last_seen_idx
    on public.compat_matrix_rollup (last_seen_at desc);

create index if not exists compat_matrix_rollup_codec_idx
    on public.compat_matrix_rollup (codec, transport);

alter table public.compat_matrix_rollup enable row level security;
revoke all on table public.compat_matrix_rollup from public, anon, authenticated;
grant select on table public.compat_matrix_rollup to anon, authenticated;
grant select, insert, update, delete on table public.compat_matrix_rollup to service_role;

drop policy if exists "compat_matrix_rollup_public_read" on public.compat_matrix_rollup;
create policy "compat_matrix_rollup_public_read"
    on public.compat_matrix_rollup
    for select
    to anon, authenticated
    using (true);

-- Read-only summary view (security_invoker so RLS is always enforced)
create or replace view public.compat_matrix_summary
with (security_invoker = true) as
select
    (r.adapter_vid || ':' || r.adapter_pid) as adapter_id,
    r.adapter_vid,
    r.adapter_pid,
    r.adapter_vendor,
    nullif(r.adapter_chip, '') as adapter_chip,
    nullif(r.device_oui, '') as device_oui,
    nullif(r.device_model, '') as device_model,
    r.transport,
    nullif(r.codec, '') as codec,
    nullif(r.sample_rate_hz, 0) as sample_rate_hz,
    nullif(r.bit_depth, 0) as bit_depth,
    r.connected_count,
    r.fallback_count,
    r.failed_count,
    (r.connected_count + r.fallback_count + r.failed_count) as total_reports,
    round(
        100.0 * (r.connected_count + r.fallback_count)
        / nullif(r.connected_count + r.fallback_count + r.failed_count, 0),
        1
    ) as success_rate_pct,
    r.last_app_version,
    r.first_seen_at,
    r.last_seen_at
from public.compat_matrix_rollup as r;

revoke all on public.compat_matrix_summary from public;
grant select on public.compat_matrix_summary to anon, authenticated, service_role;

-- ---------------------------------------------------------------------------
-- 4. Atomic ingestion RPC (service_role only; SECURITY INVOKER)
-- ---------------------------------------------------------------------------
create or replace function public.submit_compat_report(
    p_rate_bucket text,
    p_rate_limit integer,
    p_window_seconds integer,
    p_report jsonb
)
returns jsonb
language plpgsql
security invoker
set search_path = ''
as $$
declare
    v_now timestamptz := now();
    v_day date := (v_now at time zone 'utc')::date;
    v_hits integer;
    v_id uuid;
    v_outcome text := p_report->>'outcome';
    v_selected_codec text := coalesce(p_report->>'selected_codec', '');
    v_requested_codec text := coalesce(p_report->>'requested_codec', '');
    v_rollup_codec text := coalesce(nullif(v_selected_codec, ''), v_requested_codec, '');
    v_adapter_chip text := coalesce(p_report->>'adapter_chip', '');
    v_device_oui text := coalesce(p_report->>'device_oui', '');
    v_device_model text := coalesce(p_report->>'device_model', '');
    v_sample_rate integer := coalesce((p_report->>'sample_rate_hz')::integer, 0);
    v_bit_depth integer := coalesce((p_report->>'bit_depth')::integer, 0);
    v_offered text[];
begin
    -- 1. Enforce atomic fixed-window rate limit
    insert into public.compat_rate_limits (bucket_key, window_start, hits)
    values (p_rate_bucket, v_now, 1)
    on conflict (bucket_key) do update
        set window_start = case
                when public.compat_rate_limits.window_start + make_interval(secs => greatest(p_window_seconds, 1)) <= v_now
                    then v_now
                else public.compat_rate_limits.window_start
            end,
            hits = case
                when public.compat_rate_limits.window_start + make_interval(secs => greatest(p_window_seconds, 1)) <= v_now
                    then 1
                else public.compat_rate_limits.hits + 1
            end
    returning hits into v_hits;

    if v_hits > greatest(p_rate_limit, 1) then
        return jsonb_build_object('status', 'rate_limited');
    end if;

    -- 2. Parse offered_codecs JSON array cleanly
    select coalesce(array_agg(elem), '{}'::text[])
      into v_offered
      from jsonb_array_elements_text(coalesce(p_report->'offered_codecs', '[]'::jsonb)) as elem;

    -- 3. Insert raw observation (deduplicated per UTC day + HMAC hash)
    insert into public.compat_reports (
        day_bucket,
        dedup_hash,
        app_version,
        arch,
        channel,
        install_mode,
        windows_build,
        adapter_vid,
        adapter_pid,
        adapter_vendor,
        adapter_chip,
        adapter_bt_version,
        adapter_le_audio,
        adapter_driver,
        adapter_fw_status,
        device_oui,
        device_model,
        device_vendor,
        le_mode,
        transport,
        multi_adapter,
        offered_codecs,
        requested_codec,
        selected_codec,
        fallback_occurred,
        sample_rate_hz,
        bit_depth,
        bitrate_kbps,
        abr,
        low_latency,
        outcome,
        error_code,
        codec_stop_kind
    )
    values (
        v_day,
        nullif(p_report->>'dedup_hash', ''),
        p_report->>'app_version',
        p_report->>'arch',
        p_report->>'channel',
        p_report->>'install_mode',
        (p_report->>'windows_build')::integer,
        p_report->>'adapter_vid',
        p_report->>'adapter_pid',
        p_report->>'adapter_vendor',
        nullif(v_adapter_chip, ''),
        nullif(p_report->>'adapter_bt_version', ''),
        case when p_report ? 'adapter_le_audio' and jsonb_typeof(p_report->'adapter_le_audio') = 'boolean'
             then (p_report->>'adapter_le_audio')::boolean else null end,
        p_report->>'adapter_driver',
        p_report->>'adapter_fw_status',
        v_device_oui,
        v_device_model,
        nullif(p_report->>'device_vendor', ''),
        p_report->>'le_mode',
        p_report->>'transport',
        coalesce((p_report->>'multi_adapter')::boolean, false),
        v_offered,
        nullif(v_requested_codec, ''),
        nullif(v_selected_codec, ''),
        coalesce((p_report->>'fallback_occurred')::boolean, false),
        nullif(v_sample_rate, 0),
        nullif(v_bit_depth, 0),
        case when p_report ? 'bitrate_kbps' and jsonb_typeof(p_report->'bitrate_kbps') = 'number'
             then (p_report->>'bitrate_kbps')::integer else null end,
        case when p_report ? 'abr' and jsonb_typeof(p_report->'abr') = 'boolean'
             then (p_report->>'abr')::boolean else null end,
        case when p_report ? 'low_latency' and jsonb_typeof(p_report->'low_latency') = 'boolean'
             then (p_report->>'low_latency')::boolean else null end,
        v_outcome,
        nullif(p_report->>'error_code', ''),
        nullif(p_report->>'codec_stop_kind', '')
    )
    on conflict (day_bucket, dedup_hash) where dedup_hash is not null do nothing
    returning id into v_id;

    if v_id is null then
        return jsonb_build_object('status', 'duplicate');
    end if;

    -- 4. Update public aggregate rollup atomically
    insert into public.compat_matrix_rollup (
        adapter_vid,
        adapter_pid,
        adapter_vendor,
        adapter_chip,
        device_oui,
        device_model,
        transport,
        codec,
        sample_rate_hz,
        bit_depth,
        connected_count,
        fallback_count,
        failed_count,
        last_app_version,
        first_seen_at,
        last_seen_at
    )
    values (
        p_report->>'adapter_vid',
        p_report->>'adapter_pid',
        p_report->>'adapter_vendor',
        v_adapter_chip,
        v_device_oui,
        v_device_model,
        p_report->>'transport',
        v_rollup_codec,
        v_sample_rate,
        v_bit_depth,
        case when v_outcome = 'connected' then 1 else 0 end,
        case when v_outcome = 'fallback' then 1 else 0 end,
        case when v_outcome = 'failed' then 1 else 0 end,
        p_report->>'app_version',
        v_now,
        v_now
    )
    on conflict (
        adapter_vid,
        adapter_pid,
        adapter_vendor,
        adapter_chip,
        device_oui,
        device_model,
        transport,
        codec,
        sample_rate_hz,
        bit_depth
    ) do update set
        connected_count = public.compat_matrix_rollup.connected_count + excluded.connected_count,
        fallback_count  = public.compat_matrix_rollup.fallback_count  + excluded.fallback_count,
        failed_count    = public.compat_matrix_rollup.failed_count    + excluded.failed_count,
        last_app_version = excluded.last_app_version,
        last_seen_at    = excluded.last_seen_at;

    return jsonb_build_object('status', 'recorded', 'id', v_id);
end;
$$;

revoke all on function public.submit_compat_report(text, integer, integer, jsonb) from public, anon, authenticated;
grant execute on function public.submit_compat_report(text, integer, integer, jsonb) to service_role;

-- ---------------------------------------------------------------------------
-- 5. Retention cleanup RPC (service_role only; call daily via pg_cron)
--    Example (when pg_cron is enabled):
--      select cron.schedule('prune-kikulink-compat', '17 3 * * *',
--        $$select public.prune_compat_data(180)$$);
-- ---------------------------------------------------------------------------
create or replace function public.prune_compat_data(p_raw_days integer default 180)
returns jsonb
language plpgsql
security invoker
set search_path = ''
as $$
declare
    v_days integer := greatest(coalesce(p_raw_days, 180), 7);
    v_reports_deleted integer := 0;
    v_buckets_deleted integer := 0;
begin
    delete from public.compat_reports
     where created_at < now() - make_interval(days => v_days);
    get diagnostics v_reports_deleted = row_count;

    delete from public.compat_rate_limits
     where window_start < now() - interval '2 days';
    get diagnostics v_buckets_deleted = row_count;

    return jsonb_build_object(
        'reports_deleted', v_reports_deleted,
        'rate_buckets_deleted', v_buckets_deleted,
        'retention_days', v_days
    );
end;
$$;

revoke all on function public.prune_compat_data(integer) from public, anon, authenticated;
grant execute on function public.prune_compat_data(integer) to service_role;

commit;
