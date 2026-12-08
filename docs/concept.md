# `review`: a review tool for agent and human changes

Concept and requirements, distilled from a grilling session on 2026-12-08.
This document records decisions and open questions. It is not a stable
spec: the tool only has to work for its author.

## Goal

Replace [tuicr](https://github.com/agavra/tuicr) and
[crit](https://github.com/tomasz-tomczyk/crit) with one review tool in Rust
that:

- has a terminal UI first and a web UI second,
- tracks what was reviewed per line, not per file,
- lets agents read review comments and answer them live,
- keeps comments understandable for an agent after the reviewed commits
  were rewritten,
- works with Jujutsu and GitHub pull requests,
- runs standalone and is embedded as a library into the `h` harness
  (`~/repos/harness/docs/concept.md`).

## Requirements

| Id | Requirement | Source |
| --- | --- | --- |
| R1 | Terminal UI. | new |
| R2 | Web UI with the same features, built after the TUI. | crit |
| R3 | Hunks can be marked as viewed one by one. | tuicr |
| R4 | Arbitrary lines can be marked as reviewed. | new |
| R5 | In a single-commit view a mark covers that commit only. Marking a file while one commit is selected marks that commit's hunks in the file, not the file in every commit. | tuicr dislike |
| R6 | The commit list shows which commits have all their hunks reviewed. | new |
| R7 | Individual commits can be selected, with selection semantics that need no explanation. | tuicr, tuicr dislike |
| R8 | The comment overview lists every comment of the review, whichever commits are selected. New comments on commits that were already reviewed are visible. | tuicr dislike |
| R9 | Agents can read the reviewer's comments and reply, so a conversation forms. Replies appear live. | tuicr |
| R10 | A comment keeps its meaning when the reviewed commits change. An agent always knows which lines the comment is about. | tuicr dislike |
| R11 | Review and approve workflow. | crit |
| R12 | Markdown and mermaid are rendered. | crit |
| R13 | GitHub integration: pull a PR, leave review comments. | tuicr |
| R14 | Jujutsu support. | tuicr |
| R15 | Fast: input never blocks, and first content appears within 100 ms (see [Performance](#performance-r15)). | tuicr dislike |
| R16 | Embeddable as a library. The standalone tool and the `h` integration use the same crates. | new |
| R17 | Written in Rust. | new |

## Principles

1. **The log is the truth.** Everything a reviewer or an agent does in a
   review is an appended event. Marks, threads and verdicts are derived by
   replaying events.
2. **No server.** Every process works on the shared store. A UI does not
   have to run for an agent to post.
3. **One message API, many clients.** The TUI, the web UI and `h` use the
   same requests and events. Clients never touch the repository.
4. **Only for the author.** Opinionated defaults. No stable config, API or
   file format. Extended by recompiling.
5. **Functional core, imperative shell.** Replay, mark carry-over, anchor
   matching and commit pairing are pure. The store, jj, GitHub and file
   notifications form the shell.

## Architecture

```mermaid
flowchart TD
  tui["TUI"]
  web["Web UI"]
  h["h daemon"]
  cli["Agent CLI"]
  api["Message API"]
  backend["Backend"]
  log[("Event logs")]
  jj["jj repository"]
  github["GitHub"]
  tui --> api
  web --> api
  h --> api
  api --> backend
  cli --> backend
  backend --> log
  backend --> jj
  backend --> github
```

### Crates

One cargo workspace:

| Crate | Content |
| --- | --- |
| `core` | Pure: events, replay, marks, anchors, commit pairing, the message types. |
| `backend` | Store, jj access, GitHub, document snapshots. Serves the message API. |
| `tui` | ratatui views over a transport trait. |
| `cli` | The standalone binary `review`: the TUI plus the agent subcommands. |
| `web` | Later: the web client and the server that feeds it. |

### Client and backend

- The backend runs where the repository and the store are.
- It exposes typed requests and events:
  - requests: open a review, select a range, mark, comment, give a verdict,
  - events: commit list, files, hunks (loaded lazily), threads, marks.
- A client only renders and sends requests.
- The standalone TUI links the backend and calls it in process.
- The web UI uses the same messages.

### Process model and store

- There is no server. Each review is an append-only event log on disk,
  one JSONL file per review.
- Every process (TUI, CLI, web server, `h`'s daemon) appends under a lock
  and follows the log through file notifications.
- Reviews live in a central data directory, one directory per review,
  indexed by repository path where there is one. Documents, pull requests
  and live pages do not always belong to a local repository.

Sketch of the event type. This is illustrative, not final:

```rust
struct Event {
    id: EventId,
    at: Timestamp,
    author: Author,
    kind: EventKind,
}

enum Author {
    Reviewer,
    Agent(AgentName),
    GitHub(GitHubLogin),
}

enum EventKind {
    ScopeAdded(Scope),
    LinesMarked { version: VersionId, lines: Vec<ChangedLine>, mark: Mark },
    /// Recorded when the backend sees a rewrite, because the old version
    /// can disappear from the repository later.
    MarksCarried { from: VersionId, to: VersionId, lines: Vec<ChangedLine> },
    ThreadOpened { thread: ThreadId, anchor: Anchor, label: Option<Label>, body: Markdown },
    Replied { thread: ThreadId, body: Markdown },
    ThreadResolved(ThreadId),
    ThreadReopened(ThreadId),
    VerdictGiven { verdict: Verdict, versions: Vec<VersionId> },
    DocumentSnapshotted(SnapshotId),
    PullRequestSubmitted { published: Vec<EventId> },
}

enum VersionId {
    Commit { change: ChangeId, commit: CommitId },
    Document(SnapshotId),
}

/// A changed line of one version's diff. Context lines have no identity
/// here because they need no mark.
struct ChangedLine {
    path: RepositoryPath,
    side: Side,
    line: LineNumber,
}

enum Anchor {
    Review,
    File { version: VersionId, path: RepositoryPath },
    Lines { version: VersionId, path: RepositoryPath, side: Side, lines: LineRange, quote: Quote },
}

/// What an agent receives instead of line numbers.
struct Quote {
    before: Vec<String>,
    lines: Vec<String>,
    after: Vec<String>,
}
```

## Review model

### Targets

- **Local commits:** a jj revset. The working copy is a commit in jj, so
  it can be part of the review.
- **GitHub pull requests** (see [GitHub](#github-r13)).
- **Standalone documents:** plans and markdown files (see
  [Documents](#documents)).
- **Live web pages and HTML previews:** in the web UI only (see
  [O4](#o4-live-pages-and-html-previews)).

### Scope

- A commit review's scope is a **live revset**. The review stores the
  revset as given, for example `trunk()..@-`, and evaluates it again
  whenever the repository changes.
- New commits show up by themselves, flagged as new.
- The reviewer and agents can add further revsets to a running review.
- Changes that left the scope keep their threads in the overview.
- Opening the same target again resumes its review.

### Commit selection (R7)

- A cursor plus a contiguous range. There are no checkboxes.
- Moving the cursor shows that one commit.
- Extending the selection shows the combined diff of the range.
- One key selects the whole review.

### Reviewed marks (R3 to R6)

- A mark belongs to a **changed line** (added or removed) of one jj
  change. Context lines need no mark.
- Hunks are only a display grouping. File, hunk and line marks all store
  line marks.
- A commit is fully reviewed when every changed line of it is marked. The
  commit list shows that (R6).
- **Single-commit view:** a mark covers that commit only (R5).
- **Range view:** a mark marks every per-commit changed line inside the
  marked area. That includes lines that cancel out within the range and
  were never shown.
- **After a rewrite:** the lines that the interdiff between the old and
  the new version leaves untouched stay reviewed. Changed lines become
  unreviewed.
- **Marks never move between commits.** Squashing a reviewed fixup into a
  reviewed commit makes the fixup's lines unreviewed in the target.
- **Commits without a stable change id** (a git user force-pushes a pull
  request): old and new commits are paired by patch similarity, as
  `git range-diff` does. A pair counts as one change, so the interdiff
  rule applies. Unpaired commits start unreviewed. The git backend uses
  the same pairing.

### Comments (R8 to R10)

- A comment stores the quoted lines with surrounding context, the path,
  the commit id and the change id.
- A comment **follows its content** while the lines exist, also into
  another commit.
- Once the lines changed, the comment is flagged outdated. It stays in the
  overview with its original quote and can be opened against the old
  version of the commit.
- An agent always receives the quote, never bare line numbers, plus the
  current location when the lines still exist.
- The overview lists every thread of the review, whichever commits are
  selected (R8).
- Every comment records its author. Agents can open threads of their own,
  for example review findings.
- Only the reviewer resolves threads. Agents reply and never resolve.
- A comment can carry a label: issue, suggestion, note or praise.

### Workflow (R9, R11)

- **Comments are live.** A saved comment is visible to agents at once, and
  replies appear live.
- Separately the reviewer ends a pass with a **verdict**: changes
  requested or approved. A pull request review has a third one: comment
  only.
- An agent can wait for new comments, for the verdict, or for both.
- **Approval enforces nothing.** The approve dialog shows the unreviewed
  lines and unresolved threads, and one confirmation approves anyway.
- **A verdict is bound to versions.** It records the commit ids it was
  given for. When they change, the review shows "approved, changed since"
  with the changed commits flagged. An agent that asks gets the verdict
  together with that staleness.

### Repository changes

- The backend follows jj's operation log and updates commit list, diffs,
  marks and anchors in the background.
- The view being read keeps its position.
- Changed commits and files get a flag. A rewritten commit offers its
  interdiff ("show what changed").
- The tool never snapshots the working copy by itself. The review shows
  what jj already knows. Uncommitted edits appear once any jj command ran,
  or when the reviewer presses the snapshot key.

## VCS (R14)

- jj in v1, behind a trait. Git comes later as a second implementation
  (see [O3](#o3-git-backend)).
- jj access is `jj-lib` only, in process, including fetch and working-copy
  snapshots. The tool never calls the `jj` CLI.

## GitHub (R13)

- A pull request is reviewed in a local jj clone. The tool fetches the PR
  head and reviews it as an ordinary revset, so marks, selection and
  agents work as for local commits.
- Existing PR threads are imported when the review opens and on refresh.
- New comments and replies are submitted together as one GitHub review
  with the verdict.
- There is one kind of thread. The submit dialog lists all of the
  reviewer's comments with checkboxes, and only the checked ones are
  published.
- Reviewed marks stay local.
- Access uses the token of the `gh` CLI.

## Documents

- The backend copies the file into the review store when the review opens
  and again each time the file changes on disk. No repository is needed.
- Each snapshot is a new version of one change, so marks and comments
  carry over between versions as they do between versions of a commit.
- Every line of a document can be marked and commented.
- The reviewer reads the rendered document or the diff to the version
  last reviewed.

## Rendering (R12)

- In the terminal, markdown is styled text and mermaid is box-drawing
  art. Terminals with a graphics protocol also get mermaid as images.
- Rendering applies to:
  - document reviews, with a key for the source,
  - comment bodies, so an agent can answer with a diagram,
  - changed markdown files inside a diff, which can be switched from the
    diff to a preview of the new version.
- A comment on rendered text is anchored to its source lines.
- The renderers are open (see [O2](#o2-mermaid-renderers)).

## Agent interface (R9)

- Agents outside `h` use the `review` CLI with JSON output: read threads,
  comment, reply, wait, add a revset to the scope.
- A Pi extension wraps the CLI as tools, as the tuicr tools do today.
- Inside `h` a capability calls the library.
- There is no MCP server.
- Marks and thread resolution belong to the reviewer. The CLI offers
  neither to agents.

## Terminal UI (R1)

- ratatui, fixed vim-style keys, mouse support.

## Performance (R15)

tuicr hangs when a review opens and when the selected commits change.
The budget, measured on the author's largest repository:

- Input is never blocked by repository work.
- Opening shows the commit list within 100 ms of process start.
- A selection change shows the first screen of the diff within 100 ms.
- Further files, highlighting and mark counts stream in afterwards.

## `h` integration (R16)

- Reviews go through `h`'s client protocol. The message API travels over
  it as a module channel, so a review also works remotely through the
  relay.
- `h`'s daemon links `backend`.
- `h`'s TUI client links `tui` and shows a review as a pane or overlay.
  `h` stays one binary.

## Open decisions

### O1: Web stack

Which stack the web client uses, and how the standalone tool serves it.
The server is one more process on the shared store. Decide in M4.

### O2: Mermaid renderers

- The text renderer should be the one `h` picks (its O7). Decide with
  `h`, at the latest in M2.
- Images need a second path: mermaid to a bitmap, shown through a
  terminal graphics protocol. Decide in M5.

### O3: Git backend

The trait exists from M0. Open: which library reads the repository, and
how pairing by patch similarity replaces change ids for every rewrite.
Decide when the git backend is built.

### O4: Live pages and HTML previews

In scope, web UI only. Open: what a comment is anchored to on a page, and
what an agent receives for it. Decide after M4.

### O5: Waiting

What exactly ends an agent's wait for comments: every new comment, or a
quiet period after the last one as in tuicr today. Decide in M1.

### O6: Old versions

Interdiffs and outdated comments need the old version of a commit, and jj
can garbage-collect it. Marks are safe, because the carry-over is recorded
as an event when the backend sees the rewrite. Open: whether the tool
keeps old versions alive, or an outdated comment falls back to its stored
quote alone. Decide in M1.

### O7: Wrong pairings

Pairing by patch similarity can pair the wrong commits. Open: the
similarity threshold, and how the reviewer corrects a pairing. Decide in
M3.

### O8: Retention

When a review's directory is deleted. Decide when it becomes a problem.

## Milestones

Each milestone ends with something usable.

| # | Milestone | Proves |
| --- | --- | --- |
| M0 | **Read and mark:** jj backend, live revset, commit list with cursor and range, diff within the budget, line, hunk and file marks, fully-reviewed indicator, marks carried across rewrites, automatic refresh | R3 to R7, R14, R15 |
| M1 | **Conversation:** threads, anchors that follow content, comment overview, shared event log, agent CLI, verdicts, Pi extension. Replaces tuicr for local reviews. | R8 to R11 |
| M2 | **Documents:** snapshots, markdown and mermaid as text. Replaces crit plan reviews. | R12 |
| M3 | **GitHub:** fetch a PR, import threads, pairing by patch similarity, submit. Replaces tuicr completely. | R13 |
| M4 | **Web UI** (decide O1) | R2 |
| M5 | **Mermaid images** in the terminal (decide O2) | R12 |
| M6 | **`h` integration:** message API over `h`'s protocol, `tui` crate in `h`'s client | R16 |
| Later | Live pages and HTML previews (decide O4) · git backend (decide O3) | |

## Risks

- **`jj-lib` only:** its API is unstable, so a jj release can break the
  build. The tool writes operations (fetch, snapshot) with a pinned
  library version that can differ from the installed `jj`. It also has to
  load the user's jj config itself, or revset aliases such as `trunk()`
  do not resolve. Check whether `jj-lib`'s fetch spawns `git`.
- **The 100 ms budget on a large repository:** loading the repository and
  evaluating the revset are on the path to the first frame. Measure in M0
  before building on it.
- **Shared store:** several writers, partial lines after a crash, and file
  notifications that some filesystems drop. Needs a lock, a tolerant
  reader and a polling fallback.
- **Squashing fixups costs marks:** by decision, the lines of a squashed
  fixup are unreviewed in the target. If that becomes tedious, the
  alternative is matching marks by content across commits.
- **Garbage-collected versions** (O6).
- **Scope:** four targets and two UIs. Keep each milestone shippable and
  resist building later milestones early.
