// BlueCaster: removes posts with commands that download and run code.
//
// On an event it checks the post the event is about. With --sweep it checks
// everything changed in the last hours, which also covers pull request
// reviews: their events have a read-only token on pull requests from forks.
// --dry-run only reports. Logs never contain the text of a post.
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { findMaliciousCommand } from "./malicious_commands.mjs";

const NOTICE = "This post was removed automatically because it contained a command that downloads and runs code.";
const TRUSTED = new Set(["OWNER", "MEMBER", "COLLABORATOR"]);
// Dependabot quotes release notes, which can contain install commands
const TRUSTED_BOTS = new Set(["dependabot", "github-actions"]);

export function isTrusted({ association, login, bot }) {
  return TRUSTED.has(association) || (bot === true && TRUSTED_BOTS.has(login));
}

const EVENTS = {
  issues: ["Issue", "issue"],
  issue_comment: ["IssueComment", "comment"],
  pull_request_target: ["PullRequest", "pull_request"],
  discussion: ["Discussion", "discussion"],
  discussion_comment: ["DiscussionComment", "comment"],
};

const textOf = (post) => [post.title, post.body].filter(Boolean).join("\n");

export function itemFromEvent(name, event) {
  const [kind, key] = EVENTS[name];
  const post = event[key];
  return {
    kind,
    id: post.node_id,
    url: post.html_url,
    text: textOf(post),
    association: post.author_association,
    login: post.user?.login.replace(/\[bot\]$/, ""),
    bot: post.user?.type === "Bot",
  };
}

async function graphql(query, variables) {
  const response = await fetch("https://api.github.com/graphql", {
    method: "POST",
    headers: { authorization: `Bearer ${process.env.GH_TOKEN}`, "user-agent": "moderate" },
    body: JSON.stringify({ query, variables }),
  });
  const result = await response.json().catch(() => ({}));
  if (!response.ok || result.errors) {
    const error = new Error(result.errors?.map((e) => e.message).join("; ") ?? `HTTP ${response.status}`);
    error.gone = result.errors?.every((e) => e.type === "NOT_FOUND") ?? false;
    throw error;
  }
  return result.data;
}

const mutate = (name, input) =>
  graphql(
    `mutation($input: ${name[0].toUpperCase()}${name.slice(1)}Input!) { ${name}(input: $input) { clientMutationId } }`,
    { input },
  );

/** Clears a post that cannot be deleted, then closes and locks it. */
async function clear(kind, id) {
  const issue = kind === "Issue";
  await mutate(`update${kind}`, { [issue ? "id" : "pullRequestId"]: id, title: "Removed", body: NOTICE });
  await mutate(`close${kind}`, { [issue ? "issueId" : "pullRequestId"]: id });
  await mutate("lockLockable", { lockableId: id, lockReason: "SPAM" });
  return "cleared, closed and locked";
}

async function remove({ kind, id }) {
  switch (kind) {
    case "Issue":
      // Deleting an issue takes admin rights, which the workflow's token lacks
      try {
        await mutate("deleteIssue", { issueId: id });
        return "deleted";
      } catch {
        return clear(kind, id);
      }
    case "PullRequest":
      return clear(kind, id);
    case "PullRequestReview":
      await mutate("updatePullRequestReview", { pullRequestReviewId: id, body: NOTICE });
      return "cleared";
    default:
      await mutate(`delete${kind}`, { id });
      return "deleted";
  }
}

const POST = "__typename id url body updatedAt authorAssociation author { __typename login }";
const RECENT = "first: 25, orderBy: { field: UPDATED_AT, direction: DESC }";
const SWEEPS = [
  `issues(${RECENT}) { nodes { title ${POST} comments(last: 50) { nodes { ${POST} } } } }`,
  `pullRequests(${RECENT}) { nodes { title ${POST} comments(last: 50) { nodes { ${POST} } }
     reviews(last: 30) { nodes { ${POST} comments(last: 30) { nodes { ${POST} } } } } } }`,
  `discussions(${RECENT}) { nodes { title ${POST}
     comments(last: 30) { nodes { ${POST} replies(last: 20) { nodes { ${POST} } } } } } }`,
];

async function recentItems(hours) {
  const [owner, name] = process.env.GITHUB_REPOSITORY.split("/");
  const results = await Promise.all(
    SWEEPS.map((part) =>
      graphql(`query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { ${part} } }`, { owner, name }),
    ),
  );
  const since = Date.now() - hours * 3600_000;
  const items = [];
  const visit = (post) => {
    if (Date.parse(post.updatedAt) >= since) {
      items.push({
        kind: post.__typename,
        id: post.id,
        url: post.url,
        text: textOf(post),
        association: post.authorAssociation,
        login: post.author?.login,
        bot: post.author?.__typename === "Bot",
      });
    }
    for (const list of [post.comments, post.reviews, post.replies]) list?.nodes.forEach(visit);
  };
  for (const { repository } of results) Object.values(repository).forEach((list) => list.nodes.forEach(visit));
  return items;
}

async function main(args) {
  const dryRun = args.includes("--dry-run");
  const items = args.includes("--sweep")
    ? await recentItems(Number(process.env.HOURS || 6))
    : [itemFromEvent(process.env.GITHUB_EVENT_NAME, JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH, "utf8")))];
  let found = 0;
  for (const item of items) {
    const rule = isTrusted(item) ? null : findMaliciousCommand(item.text);
    if (!rule) continue;
    found += 1;
    try {
      const outcome = dryRun ? "would be removed" : await remove(item);
      console.log(`::notice::${item.kind} by ${item.login ?? "ghost"} ${outcome} (${rule}): ${item.url}`);
    } catch (error) {
      if (error.gone) continue; // already deleted by someone else
      console.log(`::error::${item.kind} not removed (${rule}): ${item.url}: ${error.message}`);
      process.exitCode = 1;
    }
  }
  console.log(`${items.length} checked, ${found} found`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main(process.argv.slice(2));
