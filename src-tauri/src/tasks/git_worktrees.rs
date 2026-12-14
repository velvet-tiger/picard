//! Removes linked git worktrees whose work is safely elsewhere.
//!
//! A worktree is removed only when every one of these holds:
//! - it is a linked worktree (not the main one), not locked, not prunable
//! - it sits inside a root on this volume and is not excluded (`check_target`)
//! - no running process is working inside it (`lsof`)
//! - it points back at the repo that lists it, and its HEAD is the one that
//!   repo lists. A copied repo, made with `cp -R` or Finder's Duplicate, still
//!   lists the original's worktrees, with the HEAD each had when copied.
//! - no rebase, `git am`, merge, cherry-pick, revert, bisect or notes merge
//!   is paused in it
//! - each of its own refs, under `refs/worktree/` and `refs/bisect/`, points
//!   at a commit that another local branch holds. Removal deletes them.
//! - `git status --porcelain` is empty, so nothing uncommitted or untracked.
//!   The exceptions are a partly deleted worktree and one that holds only
//!   untracked agent config, both described below.
//! - any checked-out submodule is clean and holds no commit missing from its
//!   remote branches (`GitCmd::unsafe_to_inspect`)
//! - it is done and the folder has been idle for `min_idle`, or it waits and
//!   the folder has been idle for `stale_after`. It waits when only its own
//!   branch's upstream holds its commits, or when it is done but made
//!   commits that are now on no branch.
//!
//! A worktree is done when another local branch holds its HEAD. Any branch in
//! `refs/heads` counts except the worktree's own, even one checked out in
//! another linked worktree. A symbolic ref there is only another name for a
//! ref, so it never counts. Neither do remote-tracking branches. No default
//! branch is needed, so a repo whose only branch is `trunk` is checked too.
//!
//! A worktree is also done when no other branch holds HEAD, but other local
//! branches hold a cherry-picked copy of each commit that no other branch
//! holds. The copies can be spread over several branches. Git's patch ids
//! decide what is a copy, as they do when `git rebase` drops commits that are
//! already upstream. They have limits:
//! - Only the change is compared. Commit messages, authors and dates are not.
//! - Whitespace is ignored everywhere, including indentation and string
//!   literals. An empty commit matches any other empty commit.
//! - A binary file that `.gitattributes` marks as text is compared as text.
//! - A merge commit has no patch id. A merge among the commits fails this
//!   rule, because it could hold a conflict resolution that no copy has.
//! - One copy matches every commit that makes the same change, such as a
//!   change made, reverted and made again. Two such commits fail this rule.
//! - A copy still counts after its branch reverts it. A commit that
//!   reapplies a reverted change also counts as a copy of the original.
//!
//! A failed match only fails this rule. A pushed branch still waits for
//! `stale_after`. An error here, such as a blob missing from a partial clone,
//! counts as no match, and the pushed check still runs.
//!
//! A done worktree can still hold commits that no branch does. A detached
//! worktree can make a commit and then check out another one, after which
//! only its HEAD reflog reaches that commit. Removal deletes that reflog. So
//! a done worktree whose reflog shows a commit made in it, which no other
//! local branch holds and which has no copy on one, waits for `stale_after`
//! instead. Commits it only checked out or reset to do not count. That
//! includes a commit made outside the reflog, for example with `git
//! commit-tree`, and then reached with `checkout` or `reset`. Drafts with a
//! copy on a branch do not count, such as commits from before a plain
//! rebase. A squash or fixup rebase leaves originals with no copy, so the
//! worktree waits. The reflog message decides: `ONLY_MOVED` lists the plain
//! movements, and any other message, even an unknown one, counts as a
//! commit made here. An empty message counts as a movement only on the
//! entry that created the worktree (old value all zeros), which `git
//! worktree add` writes. `log --walk-reflogs` cannot show old values, so
//! Picard reads them from the reflog file. If the search for copies fails,
//! or would pass `REFLOG_COPY_LIMIT`, the worktree waits. With no reflog
//! there is nothing to read.
//!
//! A branch holding the commits shows they survive, not that the work was
//! finished. A branch stacked on top of the worktree's branch counts, and so
//! does a branch that merged it in only to sync. The worktree's own branch is
//! kept, so no commit is lost. A detached worktree has no branch. Once it is
//! removed, its own commits are unreachable, and the next `git gc` can delete
//! them. Picard logs the HEAD of each detached worktree it removes, so `git
//! fsck --lost-found` can find it before then. Ignored files in the worktree
//! are lost either way.
//!
//! The candidate reason says why a worktree is done. When a merge commit, or a
//! `merge` entry in another branch's reflog, records the merge, the reason
//! names it, as in "merged into dev by abc1234" or "merged into dev
//! (reflog)". Otherwise it names the branch, as in "on main", or says
//! "cherry-picked to another branch". Only the wording depends on this. A
//! worktree that waited says "idle 20 days" when it is only pushed, and "has
//! commits on no branch, idle 20 days" when the reflog made it wait.
//!
//! A worktree whose status lists deleted tracked files and nothing else is
//! partly deleted. A `git worktree remove` that was stopped part way leaves
//! one, and the rest of it stays on disk for ever if nobody finishes the job.
//! Git refuses it, so Picard removes it with `--force`, and only when its
//! commits are safe by the rules above and nothing else has changed in it.
//! A person can also be deleting files on purpose, so it always waits for
//! `stale_after`, and the folder mtimes that record a deletion count towards
//! its idle time. Its reason starts with "partly deleted".
//!
//! A worktree whose status lists only untracked copies of the main
//! checkout's agent config holds only agent config. Tools such as Automatic
//! write the same config into every worktree, and the repo's `.gitignore` at
//! the worktree's commit may not cover it. Each status line must be untracked
//! (`??`), and the first part of its path must be one of the `activity_ignore`
//! names, the same list that never counts as activity. Each path must also
//! exist in the main checkout with the same content: the same bytes for a
//! file, and for a symlink the same target or the same place inside its own
//! checkout. A name alone is not enough, because
//! a person can draft real work there, such as a new skill, and the idle time
//! skips those names. A file found only in the worktree, a tracked file that
//! was edited, and a nested repo or worktree (listed as a folder with a
//! trailing `/`) all keep the worktree. Its commits are judged by the rules
//! above. Git refuses it, so Picard removes it with `--force`, after the same
//! late status check as a partly deleted one. Its reason ends with "holds
//! only agent config".
//!
//! Picard also looks for broken worktrees: folders whose `.git` file names a
//! worktree record that no longer exists. A failed removal leaves one. Git
//! cannot run there and no longer lists it, so nothing shows whether work
//! would be lost. They are reported as notices, and Picard never removes one
//! on its own. A person can check one and send it to the Trash from the Clean
//! window. See `notice_actions`.
//!
//! Each candidate is judged again just before removal, with the repo's
//! worktrees and branches read afresh. One found done must still be done.
//! Its HEAD is read once more right before `git worktree remove`, and a HEAD
//! that moved keeps it.
//!
//! Removal is `git worktree remove` without `--force`, so git refuses anything
//! dirty or locked as a second guard. The exceptions are a worktree with
//! checked-out submodules and a partly deleted one, which git removes only
//! with `--force`. One `--force` still refuses a locked worktree.
//!
//! Branches are kept, with one exception. Claude Code names the branch of
//! each isolated sub-agent `worktree-agent-<id>`, and sub-agents often move
//! their worktree off it, so these pile up. After a run removes a worktree,
//! Picard deletes that repo's `worktree-agent-*` branches that no worktree
//! has checked out, whose tip another local branch holds, and whose reflog
//! has been quiet for `min_idle`. See `spent_agent_branches`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow};
use walkdir::WalkDir;

use super::git::{GitCmd, SAFETY_STATUS, WorktreeEntry, is_git_store, parse_worktree_list};
use super::in_use::InUse;
use super::stale_dirs::{FINDER_METADATA, is_file, is_skipped, newest_mtime};
use super::{Candidate, CleanupTask, Ctx, Estimate, Notice, Removed, Report, check_target};

/// Folders never descended into while looking for repos.
pub(super) const SKIP_DIRS: &[&str] = &["node_modules", "target", ".git"];
pub(super) const SEARCH_DEPTH: usize = 8;

/// The largest `.git` file Picard reads. Git writes one line holding a path,
/// so anything larger is not one of git's.
const GIT_FILE_LIMIT: u64 = 16 * 1024;

/// The ref prefix Claude Code gives the branch of each sub-agent worktree.
const AGENT_BRANCH_PREFIX: &str = "refs/heads/worktree-agent-";
/// `AGENT_BRANCH_PREFIX` as a `for-each-ref` pattern. A pattern without a
/// wildcard only matches whole path components, so the `*` is needed.
const AGENT_BRANCH_PATTERN: &str = "refs/heads/worktree-agent-*";

/// Supplies the in-use list. `lsof` in the app, a fixed list in tests.
pub type InUseSource = Arc<dyn Fn() -> Result<InUse> + Send + Sync>;

/// Where a worktree's commits are, which decides whether and when it can go.
#[derive(Debug, PartialEq)]
enum Standing {
    /// It is done: another local branch holds its HEAD, or holds a
    /// cherry-picked copy of each commit that no other branch holds. It can
    /// go once idle for `min_idle`. Holds the start of the candidate reason,
    /// such as "on main".
    Done(String),
    /// Its commits survive the removal, but it must wait for `stale_after`.
    Elsewhere(Wait),
    /// Removing it could lose commits.
    Unsafe,
}

/// Why a worktree whose commits survive must still wait for `stale_after`.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Wait {
    /// Only its upstream holds its commits.
    Pushed,
    /// It would be done, but its HEAD reflog shows commits made in it that
    /// no branch holds, with no copy on another branch.
    Unbranched,
    /// Its status lists only deleted tracked files. See `Tree::PartlyDeleted`.
    PartlyDeleted,
}

impl Wait {
    /// How the candidate reason starts, before the idle time. A done
    /// worktree's reason starts with how it is done, such as "on main", so
    /// `waits_for_stale_after` can tell the kinds apart when a candidate is
    /// judged again.
    fn prefix(self) -> &'static str {
        match self {
            Wait::Pushed => "idle ",
            Wait::Unbranched => "has commits on no branch, idle ",
            Wait::PartlyDeleted => "partly deleted, idle ",
        }
    }
}

/// What `git status` found in a worktree that is safe to judge.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Tree {
    /// Nothing uncommitted or untracked.
    Clean,
    /// Deleted tracked files and nothing else. The usual cause is a `git
    /// worktree remove` that stopped part way.
    PartlyDeleted,
    /// The root `.gitignore` is deleted, and untracked entries show. See
    /// `lost_its_gitignore`. It is reported, and never removed.
    GitignoreLost,
    /// Untracked copies of the main checkout's agent config and nothing
    /// else. See `copies_of_main_config`.
    AgentConfig,
}

/// What a scan decided about one worktree.
#[derive(Debug, PartialEq)]
enum Assessed {
    /// It can be removed, for this reason, from this moment on.
    Candidate(String, SystemTime),
    /// It stays, and a person should look at it.
    GitignoreLost,
    Kept,
}

impl Standing {
    /// The standing of a worktree with `tree`. A partly deleted one always
    /// waits for `stale_after`, however done it is. An unsafe one stays unsafe.
    fn with_tree(self, tree: Tree) -> Standing {
        match (tree, self) {
            (Tree::Clean | Tree::AgentConfig, standing) | (_, standing @ Standing::Unsafe) => {
                standing
            }
            (Tree::PartlyDeleted, _) => Standing::Elsewhere(Wait::PartlyDeleted),
            (Tree::GitignoreLost, _) => Standing::Unsafe,
        }
    }
}

/// True if candidate reason `reason` is one for a worktree that waited for
/// `stale_after`, rather than one found done.
fn waits_for_stale_after(reason: &str) -> bool {
    [Wait::Pushed, Wait::Unbranched, Wait::PartlyDeleted]
        .iter()
        .any(|w| reason.starts_with(w.prefix()))
}

/// Whether other local branches hold a copy of each commit that no other
/// branch holds.
#[derive(Debug, PartialEq)]
enum Copies {
    All,
    /// They do not. Holds why, for the debug log.
    Missing(String),
}

/// The candidate reason for a worktree whose commits were all cherry-picked.
const CHERRY_PICKED: &str = "cherry-picked to another branch";

/// HEAD reflog messages that show HEAD only moved to a commit that already
/// existed. The new commit of any other entry, including one with a message
/// not listed here, counts as made in the worktree. An unknown message can
/// therefore only make a worktree wait longer.
const ONLY_MOVED: &[&str] = &[
    "checkout:",
    "reset:",
    "rebase (start)",
    "rebase (finish)",
    "rebase (abort)",
    "rebase -i (start)",
    "rebase -i (finish)",
    "rebase -i (abort)",
];

/// Lists refs with whether each is symbolic. Ref names cannot hold a tab.
const REF_FORMAT: &str = "--format=%(refname)%09%(symref)";

/// What every worktree of one repo is judged against.
struct RepoState {
    /// The repo's git common dir, canonical. A worktree whose own common dir
    /// differs belongs to another repo.
    common_dir: PathBuf,
    /// Every local branch, as a full ref name such as `refs/heads/main`.
    /// Symbolic refs are left out.
    local: Vec<String>,
    /// The branch checked out in the main worktree, if any. It proves nothing
    /// about merges. It only goes first when a reason names a branch.
    main_checkout: Option<String>,
}

impl RepoState {
    /// Every local branch but `own`, as full ref names. A full name can never
    /// be read as an option or as a commit id.
    fn others(&self, own: Option<&str>) -> Vec<&str> {
        self.local
            .iter()
            .map(String::as_str)
            .filter(|r| own.is_none_or(|b| r.strip_prefix("refs/heads/") != Some(b)))
            .collect()
    }
}

/// An error as one line, for a removal's failure reason.
fn err_text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// The most `commit...branch` ranges the reflog copy check gives git: one
/// for each commit made in the worktree, for each other branch. Each range
/// costs git a merge-base walk. On a repo with a short history, 100,000
/// ranges took 1.5 s, against git's 60 s timeout. That leaves room for repos
/// whose merge bases lie much further back. Past the limit the check is
/// skipped, and the worktree waits for `stale_after`.
const REFLOG_COPY_LIMIT: usize = 100_000;

/// The largest HEAD reflog file Picard reads to find a worktree's creation.
/// A line is about 150 bytes, so this is hundreds of thousands of entries.
/// A larger file is not read, and every empty message in it counts as a
/// commit made here.
const REFLOG_FILE_LIMIT: u64 = 64 * 1024 * 1024;

pub struct GitWorktrees {
    git: GitCmd,
    stale_after: Duration,
    min_idle: Duration,
    in_use: InUseSource,
    /// `REFLOG_COPY_LIMIT`, lowered in tests.
    reflog_copy_limit: usize,
    /// Worktrees the latest scan found with their `.gitignore` deleted. The
    /// scan already ran `status` in each, so `notices` need not run it again.
    /// `CleanupTask` calls them separately, through a shared reference, so
    /// the list needs the lock.
    gitignore_lost: Mutex<Vec<PathBuf>>,
}

impl GitWorktrees {
    pub fn new(
        git: GitCmd,
        stale_after: Duration,
        min_idle: Duration,
        in_use: InUseSource,
    ) -> Self {
        Self {
            git,
            stale_after,
            min_idle,
            in_use,
            reflog_copy_limit: REFLOG_COPY_LIMIT,
            gitignore_lost: Mutex::default(),
        }
    }

    #[cfg(test)]
    fn with_reflog_copy_limit(mut self, limit: usize) -> Self {
        self.reflog_copy_limit = limit;
        self
    }

    /// Decides whether one linked worktree is a candidate. Returns the reason if so.
    fn assess(
        &self,
        repo: &Path,
        state: &RepoState,
        wt: &WorktreeEntry,
        ctx: &Ctx,
        in_use: &InUse,
    ) -> Result<Assessed> {
        let tree = match self.inspectable(repo, state, wt, ctx, in_use)? {
            Some(Tree::GitignoreLost) => return Ok(Assessed::GitignoreLost),
            Some(tree) => tree,
            None => return Ok(Assessed::Kept),
        };
        // `standing` logs why a worktree is unsafe.
        let standing = self.standing(repo, state, wt)?.with_tree(tree);
        Ok(match self.reason(&standing, wt, ctx) {
            Some((why, at)) if tree == Tree::AgentConfig => {
                Assessed::Candidate(format!("{why}{AGENT_CONFIG_NOTE}"), at)
            }
            Some((why, at)) => Assessed::Candidate(why, at),
            None => Assessed::Kept,
        })
    }

    /// What is in the worktree, if nothing about the worktree itself rules
    /// it out, before its commits are judged. Logs why it is ruled out.
    fn inspectable(
        &self,
        repo: &Path,
        state: &RepoState,
        wt: &WorktreeEntry,
        ctx: &Ctx,
        in_use: &InUse,
    ) -> Result<Option<Tree>> {
        if wt.locked || wt.prunable || wt.bare {
            return Ok(None);
        }
        if let Err(why) = check_target(&wt.path, ctx) {
            log::debug!("worktree {}: {why}", wt.path.display());
            return Ok(None);
        }
        if in_use.contains(&wt.path) {
            log::debug!(
                "worktree {}: in use by a running process",
                wt.path.display()
            );
            return Ok(None);
        }
        if let Some(why) = self.identity_problem(state, wt)? {
            log::warn!("worktree {}: skipped: {why}", wt.path.display());
            return Ok(None);
        }
        if let Some(op) = self.git.operation_in_progress(&wt.path)? {
            log::debug!("worktree {}: has {op} in progress", wt.path.display());
            return Ok(None);
        }
        if let Some(why) = self.git.unsafe_to_inspect(&wt.path)? {
            log::warn!("worktree {}: skipped: {why}", wt.path.display());
            return Ok(None);
        }
        let status = self.git.output(&wt.path, SAFETY_STATUS)?;
        if status.trim().is_empty() {
            return Ok(Some(Tree::Clean));
        }
        if deletions_only(&status) {
            return Ok(Some(Tree::PartlyDeleted));
        }
        if lost_its_gitignore(&status) {
            return Ok(Some(Tree::GitignoreLost));
        }
        if copies_of_main_config(&status, &ctx.not_activity, &wt.path, repo) {
            return Ok(Some(Tree::AgentConfig));
        }
        log::debug!("worktree {}: has uncommitted changes", wt.path.display());
        Ok(None)
    }

    /// The candidate reason for a worktree with `standing`, and when it became
    /// eligible, or None while it has not been idle long enough.
    fn reason(
        &self,
        standing: &Standing,
        wt: &WorktreeEntry,
        ctx: &Ctx,
    ) -> Option<(String, SystemTime)> {
        let newest = match standing {
            Standing::Elsewhere(Wait::PartlyDeleted) => last_change(&wt.path, &ctx.not_activity)?,
            _ => newest_mtime(&wt.path, &ctx.not_activity)?,
        };
        let idle = ctx.now.duration_since(newest).ok()?;
        let stale = self.stale_after;
        let wait = match standing {
            Standing::Done(how) if idle >= self.min_idle => {
                let why = format!("{how}, idle {}", format_idle(idle));
                // A config may set `min_idle` above `stale_after`. Then the
                // arm below already offers it at `stale_after`.
                return Some((why, newest + self.min_idle.min(stale)));
            }
            Standing::Done(_) => Wait::Pushed,
            Standing::Elsewhere(wait) => *wait,
            Standing::Unsafe => return None,
        };
        (idle >= stale).then(|| {
            let why = format!("{}{}", wait.prefix(), format_idle(idle));
            (why, newest + stale)
        })
    }

    /// Why `wt` cannot be judged as a worktree of the repo `state` describes,
    /// if it cannot. A copied repo lists the original's worktrees, each with
    /// the HEAD it had when copied, and judging one by that HEAD could remove
    /// newer work. Only the repo the worktree points back to counts, and only
    /// the HEAD it has now.
    fn identity_problem(&self, state: &RepoState, wt: &WorktreeEntry) -> Result<Option<String>> {
        let raw = self.git.output(
            &wt.path,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-common-dir",
                "--verify",
                "HEAD",
            ],
        )?;
        let mut lines = raw.lines();
        let (Some(common), Some(head), None) = (lines.next(), lines.next(), lines.next()) else {
            anyhow::bail!(
                "git rev-parse in {}: unexpected output {raw:?}",
                wt.path.display()
            );
        };
        let common = Path::new(common)
            .canonicalize()
            .with_context(|| format!("resolving git common dir {common}"))?;
        if common != state.common_dir {
            return Ok(Some(format!(
                "belongs to the repo at {}, not the one that lists it",
                common.display()
            )));
        }
        if head != wt.head {
            return Ok(Some(format!(
                "HEAD is {head}, but its repo lists {}",
                wt.head
            )));
        }
        Ok(None)
    }

    /// Decides where a worktree's commits are, and logs why one is unsafe or
    /// must wait. Reads only; runs no program a repo can configure.
    ///
    /// Rules 1 to 3 judge HEAD. Then two checks look at what the worktree's
    /// own git dir holds, which removal deletes. A per-worktree ref holding a
    /// commit no other branch holds makes it unsafe. A commit made here, by
    /// the HEAD reflog, that no branch holds or has a copy of makes a done
    /// worktree wait for `stale_after`. Neither check ever makes it go sooner.
    fn standing(&self, repo: &Path, state: &RepoState, wt: &WorktreeEntry) -> Result<Standing> {
        let standing = self.head_standing(repo, state, wt)?;
        let path = wt.path.display();
        if standing == Standing::Unsafe {
            log::debug!(
                "worktree {path}: kept: no other local branch holds its HEAD or a copy of each of its commits, and it has no fully pushed branch"
            );
            return Ok(standing);
        }
        if let Some(why) = self.worktree_ref_problem(repo, state, wt)? {
            log::debug!("worktree {path}: kept: {why}");
            return Ok(Standing::Unsafe);
        }
        if !matches!(standing, Standing::Done(_)) {
            return Ok(standing);
        }
        match self.unkept_commit(repo, state, wt)? {
            Some(id) => {
                log::debug!(
                    "worktree {path}: waits for stale_after: commit {id} was made here, and no other branch holds it or a copy"
                );
                Ok(Standing::Elsewhere(Wait::Unbranched))
            }
            None => Ok(standing),
        }
    }

    /// Rules 1 to 3: where the worktree's HEAD and its own commits are.
    fn head_standing(
        &self,
        repo: &Path,
        state: &RepoState,
        wt: &WorktreeEntry,
    ) -> Result<Standing> {
        let others = self.other_branches_containing(repo, state, wt)?;
        if let Some(first) = others.first() {
            return Ok(Standing::Done(self.held_wording(repo, wt, &others, first)));
        }
        if self.cherry_picked(repo, state, wt) {
            return Ok(Standing::Done(CHERRY_PICKED.to_string()));
        }
        let pushed = match &wt.branch {
            Some(branch) => self.fully_pushed(repo, branch)?,
            None => false,
        };
        Ok(if pushed {
            Standing::Elsewhere(Wait::Pushed)
        } else {
            Standing::Unsafe
        })
    }

    /// Why the worktree's own refs would lose a commit on removal, if they
    /// would. Refs under `refs/worktree/` and `refs/bisect/` live in the
    /// worktree's git dir, and `for-each-ref` run in the worktree lists only
    /// its own. Removal deletes them, so each must point at a commit that
    /// another local branch holds. A ref to anything but a commit counts as a
    /// loss too.
    fn worktree_ref_problem(
        &self,
        repo: &Path,
        state: &RepoState,
        wt: &WorktreeEntry,
    ) -> Result<Option<String>> {
        let raw = self.git.output(
            &wt.path,
            &[
                "for-each-ref",
                "--format=%(objectname)%09%(objecttype)%09%(refname)",
                "refs/worktree/",
                "refs/bisect/",
            ],
        )?;
        let mut refs = Vec::new();
        for line in raw.lines() {
            let mut fields = line.splitn(3, '\t');
            let (Some(id), Some(kind), Some(name)) = (fields.next(), fields.next(), fields.next())
            else {
                anyhow::bail!("git for-each-ref printed {line:?}");
            };
            if kind != "commit" {
                return Ok(Some(format!("{name} points at a {kind}")));
            }
            refs.push((id, name));
        }
        if refs.is_empty() {
            return Ok(None);
        }
        let ids: Vec<&str> = refs.iter().map(|(id, _)| *id).collect();
        let unheld = self.unheld(repo, &ids, &state.others(wt.branch.as_deref()))?;
        Ok(refs
            .iter()
            .find(|(id, _)| unheld.contains(id))
            .map(|(id, name)| {
                format!("{name} holds commit {id}, which no other local branch holds")
            }))
    }

    /// The first commit made in the worktree, by its HEAD reflog, that no
    /// other local branch holds and that has no patch-equivalent copy on one.
    /// None when there is no such commit, or no reflog to read.
    ///
    /// A detached worktree can make a commit and then check out another one.
    /// The commit is then reachable only from the reflog, which removal
    /// deletes. Commits the worktree only checked out, or reset to, do not
    /// count: they existed already. A merge made here has no patch id, so
    /// unless a branch holds it, it has no copy. Two drafts with one patch id,
    /// such as a commit and its amended version, can share one copy here.
    fn unkept_commit(
        &self,
        repo: &Path,
        state: &RepoState,
        wt: &WorktreeEntry,
    ) -> Result<Option<String>> {
        let log = self
            .git
            .output(
                &wt.path,
                &[
                    "log",
                    "--walk-reflogs",
                    "--no-show-signature",
                    "--format=%H%x09%gs",
                    "HEAD",
                    "--",
                ],
            )
            .context("reading the worktree's HEAD reflog")?;
        let created = self.creation_commits(&wt.path)?;
        let made = made_here(&log, &created)?;
        if made.is_empty() {
            return Ok(None);
        }
        let others = state.others(wt.branch.as_deref());
        let unheld = self.unheld(repo, &made, &others)?;
        let Some(first) = unheld.first() else {
            return Ok(None);
        };
        let path = wt.path.display();
        let ranges = unheld.len().saturating_mul(others.len());
        if others.is_empty() {
            return Ok(Some(first.to_string()));
        }
        if ranges > self.reflog_copy_limit {
            log::debug!(
                "worktree {path}: not looking for copies of {} commits made here on {} branches: {ranges} ranges exceed the limit of {}",
                unheld.len(),
                others.len(),
                self.reflog_copy_limit
            );
            return Ok(Some(first.to_string()));
        }
        // Finding no copy only makes the worktree wait, so an error here,
        // such as a blob a partial clone never fetched, counts as no copy.
        let marked = match self.copied_commits(repo, &unheld, &others) {
            Ok(marked) => marked,
            Err(e) => {
                log::warn!(
                    "worktree {path}: cannot look for copies of commits made here, so it waits for stale_after: {e:#}"
                );
                return Ok(Some(first.to_string()));
            }
        };
        let copied = patch_equivalent(&marked);
        Ok(unheld
            .iter()
            .find(|id| !copied.contains(*id))
            .map(|id| id.to_string()))
    }

    /// The commits the worktree's HEAD reflog file says it was created at.
    /// `log --walk-reflogs` cannot show an entry's old value, so the file is
    /// read directly, with `read_small_file`. That runs nothing the repo
    /// configures. A missing file, a symlink, a FIFO or any other file that
    /// is not a plain file of a sane size gives no commits, so every empty
    /// reflog message counts as a commit made here.
    fn creation_commits(&self, wt: &Path) -> Result<HashSet<String>> {
        // HEAD's reflog is always `logs/HEAD` in the worktree's own git dir.
        // `--path-format=absolute --git-path logs/HEAD` would resolve a
        // symlink there to its target, which O_NOFOLLOW could then not see.
        let raw = self
            .git
            .output(wt, &["rev-parse", "--path-format=absolute", "--git-dir"])?;
        let path = Path::new(raw.strip_suffix('\n').unwrap_or(&raw)).join("logs/HEAD");
        let bytes = match read_small_file(&path, REFLOG_FILE_LIMIT) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                log::debug!(
                    "worktree {}: not reading {}: not a plain file of at most {REFLOG_FILE_LIMIT} bytes",
                    wt.display(),
                    path.display()
                );
                return Ok(HashSet::new());
            }
            // No file means no reflog, so there is nothing to read.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
            // Any other failure, such as ELOOP for a symlink, gives no
            // creation commits, so empty messages count as made here.
            Err(e) => {
                log::debug!(
                    "worktree {}: not reading {}: {e}",
                    wt.display(),
                    path.display()
                );
                return Ok(HashSet::new());
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        Ok(creation_ids(&text)
            .into_iter()
            .map(str::to_string)
            .collect())
    }

    /// Those of `ids` that none of `others` holds, in the same order.
    /// Revisions go through stdin.
    fn unheld<'a>(&self, repo: &Path, ids: &[&'a str], others: &[&str]) -> Result<Vec<&'a str>> {
        let mut input = String::new();
        for id in ids {
            input.push_str(&format!("{id}\n"));
        }
        for r in others {
            input.push_str(&format!("^{r}\n"));
        }
        let listed = self
            .git
            .output_with_input(repo, &["rev-list", "--stdin"], input)?;
        let reachable: HashSet<&str> = listed.lines().collect();
        Ok(ids
            .iter()
            .copied()
            .filter(|id| reachable.contains(id))
            .collect())
    }

    /// The start of the reason for a worktree whose HEAD `others` hold. A
    /// recorded merge only changes the wording, so a failure to read merge
    /// records falls back to naming `first`.
    fn held_wording(
        &self,
        repo: &Path,
        wt: &WorktreeEntry,
        others: &[String],
        first: &str,
    ) -> String {
        match self.merge_evidence(repo, &wt.head, others) {
            Ok(Some(how)) => how,
            Ok(None) => format!("on {first}"),
            Err(e) => {
                log::warn!(
                    "worktree {}: cannot read merge records, so the reason names the branch: {e:#}",
                    wt.path.display()
                );
                format!("on {first}")
            }
        }
    }

    /// Local branches that contain the worktree's HEAD, apart from its own.
    /// Symbolic refs are left out. The branch checked out in the main worktree
    /// comes first, then the rest by name. The order only decides which
    /// branch a reason names.
    fn other_branches_containing(
        &self,
        repo: &Path,
        state: &RepoState,
        wt: &WorktreeEntry,
    ) -> Result<Vec<String>> {
        let raw = self.git.output(
            repo,
            &[
                "for-each-ref",
                "--contains",
                &wt.head,
                REF_FORMAT,
                "refs/heads/",
            ],
        )?;
        let mut others: Vec<String> = branch_refs(&raw)?
            .into_iter()
            .filter_map(|r| r.strip_prefix("refs/heads/"))
            .filter(|b| wt.branch.as_deref() != Some(*b))
            .map(str::to_string)
            .collect();
        if let Some(main) = &state.main_checkout
            && let Some(i) = others.iter().position(|b| b == main)
        {
            let b = others.remove(i);
            others.insert(0, b);
        }
        Ok(others)
    }

    /// Why `head` counts as merged into one of `branches`, or None if nothing
    /// shows it was. A merge commit is checked first, then the reflogs.
    fn merge_evidence(
        &self,
        repo: &Path,
        head: &str,
        branches: &[String],
    ) -> Result<Option<String>> {
        if branches.is_empty() {
            return Ok(None);
        }
        if let Some(merge) = self.merge_commit_of(repo, head, branches)? {
            for b in branches {
                let tip = format!("refs/heads/{b}");
                if self
                    .git
                    .check(repo, &["merge-base", "--is-ancestor", &merge, &tip])?
                {
                    let short: String = merge.chars().take(7).collect();
                    return Ok(Some(format!("merged into {b} by {short}")));
                }
            }
        }
        Ok(self
            .reflog_merged_into(repo, head, branches)?
            .map(|b| format!("merged into {b} (reflog)")))
    }

    /// A merge commit in `branches` that has `head` as a non-first parent.
    /// Refs go through stdin in full, so no number of branches overflows the
    /// command line, and a ref that no longer exists is an error rather than
    /// a path to limit the history to.
    fn merge_commit_of(
        &self,
        repo: &Path,
        head: &str,
        branches: &[String],
    ) -> Result<Option<String>> {
        let mut input = format!("^{head}\n");
        for b in branches {
            input.push_str(&format!("refs/heads/{b}\n"));
        }
        let raw = self.git.output_with_input(
            repo,
            &[
                "rev-list",
                "--merges",
                "--parents",
                "--ancestry-path",
                "--stdin",
            ],
            input,
        )?;
        Ok(raw.lines().find_map(|line| {
            let mut ids = line.split_whitespace();
            let merge = ids.next()?;
            // The first parent is the branch merged into, so skip it.
            ids.skip(1)
                .any(|parent| parent == head)
                .then(|| merge.to_string())
        }))
    }

    /// The first of `branches` whose reflog records a `merge` that moved it to
    /// `head`. One git call reads every reflog, so a repo with many branches
    /// costs one process per worktree. Refs go through stdin, as in
    /// `merge_commit_of`. A missing or expired reflog reads as empty.
    /// `--no-show-signature` stops repo config from making `log` run gpg.
    fn reflog_merged_into(
        &self,
        repo: &Path,
        head: &str,
        branches: &[String],
    ) -> Result<Option<String>> {
        let input: String = branches
            .iter()
            .map(|b| format!("refs/heads/{b}\n"))
            .collect();
        let raw = self.git.output_with_input(
            repo,
            &[
                "log",
                "--walk-reflogs",
                "--no-show-signature",
                "--format=%H%x09%gD%x09%gs",
                "--stdin",
            ],
            input,
        )?;
        let merged: Vec<&str> = raw
            .lines()
            .filter_map(|line| reflog_merge_branch(line, head))
            .collect();
        Ok(branches
            .iter()
            .find(|b| merged.contains(&b.as_str()))
            .cloned())
    }

    /// True if other local branches hold a copy of each commit that no other
    /// branch holds. This rule only adds a way to be done, so an error counts
    /// as no, and the pushed check still runs. Logs why not.
    fn cherry_picked(&self, repo: &Path, state: &RepoState, wt: &WorktreeEntry) -> bool {
        match self.copies(repo, state, wt) {
            Ok(Copies::All) => true,
            Ok(Copies::Missing(why)) => {
                log::debug!("worktree {}: not cherry-picked: {why}", wt.path.display());
                false
            }
            Err(e) => {
                log::warn!(
                    "worktree {}: cannot check for cherry-picked copies: {e:#}",
                    wt.path.display()
                );
                false
            }
        }
    }

    /// Whether other local branches hold a cherry-picked copy of each commit
    /// that no other branch holds. Run only when no other branch holds HEAD.
    ///
    /// It lists those commits, and fails on a merge among them. It fails when
    /// two of them make the same change, because git would match both to one
    /// copy. Then it asks git which of them have a patch-equivalent copy on
    /// another branch, and requires all of them. Computing patch ids runs no
    /// external diff or textconv that the repo names.
    fn copies(&self, repo: &Path, state: &RepoState, wt: &WorktreeEntry) -> Result<Copies> {
        let others = state.others(wt.branch.as_deref());
        if others.is_empty() {
            return Ok(Copies::Missing("there is no other local branch".into()));
        }
        let listed = self.unique_commits(repo, &wt.head, &others)?;
        let ids = match non_merge_commits(&listed) {
            Ok(ids) if ids.is_empty() => {
                return Ok(Copies::Missing(
                    "every commit it has is on another branch".into(),
                ));
            }
            Ok(ids) => ids,
            Err(merge) => return Ok(Copies::Missing(format!("commit {merge} is a merge"))),
        };
        if let Some(why) = self.repeated_change(repo, &ids)? {
            return Ok(Copies::Missing(why));
        }
        let marked = self.copied_commits(repo, &[wt.head.as_str()], &others)?;
        let copied = patch_equivalent(&marked);
        if let Some(id) = ids.iter().find(|id| !copied.contains(*id)) {
            return Ok(Copies::Missing(format!(
                "commit {id} has no copy on another branch"
            )));
        }
        if copied.len() != ids.len() {
            return Ok(Copies::Missing(
                "git marked commits it was not expected to list".into(),
            ));
        }
        Ok(Copies::All)
    }

    /// `git rev-list --parents` for the commits `head` holds and none of
    /// `others` do. Revisions go through stdin, so no number of branches can
    /// overflow the command line, and git never reads one as a path: a ref
    /// that no longer exists is an error.
    fn unique_commits(&self, repo: &Path, head: &str, others: &[&str]) -> Result<String> {
        let mut input = format!("{head}\n");
        for r in others {
            input.push_str(&format!("^{r}\n"));
        }
        self.git
            .output_with_input(repo, &["rev-list", "--parents", "--stdin"], input)
    }

    /// Why two of `ids` count as the same change, if any do. Git marks every
    /// commit whose patch id matches a copy, so one copy would cover a change
    /// made, reverted and made again, and the net change would be lost.
    /// `diff-tree` makes the patches, with no external diff or textconv, and
    /// `patch-id` hashes them as `--cherry-mark` does, ignoring whitespace.
    fn repeated_change(&self, repo: &Path, ids: &[&str]) -> Result<Option<String>> {
        let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
        let patches = self.git.output_with_input(
            repo,
            &[
                "diff-tree",
                "--stdin",
                "-p",
                "--root",
                "--no-ext-diff",
                "--no-textconv",
            ],
            input,
        )?;
        // Moved, not copied: a large diff is held once.
        let hashed = self
            .git
            .output_with_input(repo, &["patch-id", "--stable"], patches)?;
        Ok(repeated_patch(ids, &hashed))
    }

    /// `git rev-list --cherry-mark` output for the commits on the left of
    /// `head...branch`, for each of `heads` and each of `others`. A commit
    /// that some branch holds drops out of the left side, so the left side is
    /// the commits that `heads` reach and no other branch holds. The right
    /// side is what the branches hold and `heads` do not reach. Ref names
    /// cannot contain `..`, so each line is one range. The input grows with
    /// heads times branches.
    fn copied_commits(&self, repo: &Path, heads: &[&str], others: &[&str]) -> Result<String> {
        let mut input = String::new();
        for head in heads {
            for r in others {
                input.push_str(&format!("{head}...{r}\n"));
            }
        }
        self.git.output_with_input(
            repo,
            &[
                "rev-list",
                "--left-only",
                "--cherry-mark",
                "--no-merges",
                "--stdin",
            ],
            input,
        )
    }

    /// True if `branch` has an upstream and nothing on it is unpushed.
    fn fully_pushed(&self, repo: &Path, branch: &str) -> Result<bool> {
        let upstream = self.git.output(
            repo,
            &[
                "for-each-ref",
                "--format=%(upstream)",
                &format!("refs/heads/{branch}"),
            ],
        )?;
        let upstream = upstream.trim();
        if upstream.is_empty()
            || !self
                .git
                .check(repo, &["rev-parse", "--verify", "--quiet", upstream])?
        {
            return Ok(false);
        }
        let ahead = self.git.output(
            repo,
            &[
                "rev-list",
                "--count",
                &format!("{upstream}..refs/heads/{branch}"),
                "--",
            ],
        )?;
        Ok(ahead.trim() == "0")
    }

    /// Every local branch of `repo`, as full ref names. Symbolic refs are
    /// left out.
    fn local_branches(&self, repo: &Path) -> Result<Vec<String>> {
        let raw = self
            .git
            .output(repo, &["for-each-ref", REF_FORMAT, "refs/heads/"])?;
        Ok(branch_refs(&raw)?.into_iter().map(str::to_string).collect())
    }

    /// The canonical git common dir of the repo or worktree at `dir`.
    fn common_dir(&self, dir: &Path) -> Result<PathBuf> {
        let raw = self.git.output(
            dir,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let path = Path::new(raw.strip_suffix('\n').unwrap_or(&raw));
        path.canonicalize()
            .with_context(|| format!("resolving git common dir {}", path.display()))
    }

    /// The repo's worktrees. The first entry is always the main worktree.
    fn worktrees(&self, repo: &Path) -> Result<Vec<WorktreeEntry>> {
        let raw = self
            .git
            .output(repo, &["worktree", "list", "--porcelain", "-z"])?;
        Ok(parse_worktree_list(&raw))
    }

    fn repo_state(&self, repo: &Path, worktrees: &[WorktreeEntry]) -> Result<RepoState> {
        Ok(RepoState {
            common_dir: self.common_dir(repo)?,
            local: self.local_branches(repo)?,
            main_checkout: worktrees.first().and_then(|w| w.branch.clone()),
        })
    }

    /// The candidates in `repo`. Adds worktrees that need a person to `lost`.
    fn scan_repo(
        &self,
        repo: &Path,
        ctx: &Ctx,
        in_use: &InUse,
        lost: &mut Vec<PathBuf>,
    ) -> Result<Vec<(PathBuf, String, SystemTime)>> {
        let worktrees = self.worktrees(repo)?;
        let state = self.repo_state(repo, &worktrees)?;
        let mut found = Vec::new();
        for wt in worktrees.iter().skip(1) {
            if ctx.stopped() {
                break;
            }
            match self.assess(repo, &state, wt, ctx, in_use) {
                Ok(Assessed::Candidate(reason, at)) => found.push((wt.path.clone(), reason, at)),
                Ok(Assessed::GitignoreLost) => lost.push(wt.path.clone()),
                Ok(Assessed::Kept) => {}
                Err(e) => log::warn!("worktree {}: {e:#}", wt.path.display()),
            }
        }
        Ok(found)
    }

    /// The main repo a worktree belongs to, from its common git dir.
    fn repo_of(&self, worktree: &Path) -> Result<PathBuf> {
        let common = self.common_dir(worktree)?;
        common
            .parent()
            .map(Path::to_path_buf)
            .with_context(|| format!("git common dir {} has no parent", common.display()))
    }

    /// Judges candidate `c` again, with the repo's worktrees and branches read
    /// afresh. Returns its entry if it is still a candidate of the same kind.
    /// One found done must still be done. One found stale must still have its
    /// commits somewhere. `canon` is the candidate's canonical path. Locks are
    /// left to `git worktree remove`, which refuses a locked worktree.
    fn recheck(&self, repo: &Path, c: &Candidate, canon: &Path) -> Result<WorktreeEntry, String> {
        let worktrees = self.worktrees(repo).map_err(err_text)?;
        let Some(wt) = worktrees
            .iter()
            .skip(1)
            .find(|w| w.path.canonicalize().is_ok_and(|p| p == canon))
        else {
            return Err("is no longer a linked worktree of its repo".to_string());
        };
        let state = self.repo_state(repo, &worktrees).map_err(err_text)?;
        if let Some(why) = self.identity_problem(&state, wt).map_err(err_text)? {
            return Err(why);
        }
        if let Some(op) = self.git.operation_in_progress(&wt.path).map_err(err_text)? {
            return Err(format!("has {op} in progress"));
        }
        match self.standing(repo, &state, wt).map_err(err_text)? {
            Standing::Done(_) => Ok(wt.clone()),
            Standing::Elsewhere(_) if waits_for_stale_after(&c.reason) => Ok(wt.clone()),
            Standing::Elsewhere(_) => {
                Err("is no longer done, so it waits for stale_after".to_string())
            }
            Standing::Unsafe => Err("removing it could now lose commits".to_string()),
        }
    }

    /// True if a file under the worktree was written after the run started.
    /// The checks before removal take seconds on a large repo, and `--force`
    /// skips git's own. A file written since the run started, even an ignored
    /// one that status does not list, means someone is working here. A commit
    /// in a submodule writes only to its repository, so those are walked too
    /// when `stores` says removal will delete them. A commit in a nested clone
    /// writes only to its `.git`, which the walk of the worktree skips, so
    /// each of those is walked as well.
    fn written_during_run(&self, c: &Candidate, ctx: &Ctx, stores: bool) -> Result<bool, String> {
        let mut walked = vec![(c.path.clone(), true)];
        if stores {
            let modules = self.git.submodule_store_root(&c.path).map_err(err_text)?;
            walked.push((modules, false));
        }
        let clones = self.git.nested_git_dirs(&c.path).map_err(err_text)?;
        walked.extend(clones.into_iter().map(|dir| (dir, false)));
        Ok(walked
            .iter()
            .any(|(dir, skip_build)| written_since(dir, ctx.now, *skip_build)))
    }

    /// Refuses removal if the worktree's HEAD is no longer the commit
    /// `recheck` judged. Run last before `git worktree remove`, because the
    /// checks before it take time and HEAD can move meanwhile.
    fn head_unmoved(&self, wt: &WorktreeEntry) -> Result<(), String> {
        let now = self
            .git
            .output(&wt.path, &["rev-parse", "--verify", "HEAD"])
            .map_err(err_text)?;
        if now.trim_end() != wt.head {
            return Err("HEAD moved since it was checked".to_string());
        }
        Ok(())
    }

    /// Refuses removal if partly deleted `c` has changed within `stale_after`.
    /// A deletion leaves no file to see, so the checks that look for writes
    /// since the run started cannot catch one made after the scan.
    fn stale_after_passed(&self, c: &Candidate, ctx: &Ctx) -> Result<(), String> {
        let stale = self.stale_after;
        let idle = last_change(&c.path, &ctx.not_activity)
            .and_then(|newest| ctx.now.duration_since(newest).ok());
        match idle {
            Some(idle) if idle >= stale => Ok(()),
            _ => Err("changed too recently, so it waits for stale_after".to_string()),
        }
    }

    /// What `c`'s status shows, or why that refuses removal. A partly
    /// deleted worktree must list only deleted files. Any other must list
    /// nothing, or only untracked copies of agent config in `main`, the
    /// repo's main checkout. See `copies_of_main_config`. Both of
    /// those kinds need `--force`, so the `.git` file must be there too.
    /// Without it, git run in the folder finds the enclosing repo and reports
    /// on that one instead.
    fn status_allows_removal(
        &self,
        c: &Candidate,
        agent_config: &[String],
        main: &Path,
    ) -> Result<Tree, String> {
        let status = self.git.output(&c.path, SAFETY_STATUS).map_err(err_text)?;
        let partly_deleted = is_partly_deleted(c);
        if !partly_deleted && status.trim().is_empty() {
            return Ok(Tree::Clean);
        }
        if !is_file(&c.path.join(".git")) {
            return Err("no longer has its .git file".to_string());
        }
        let tree = if partly_deleted {
            if !deletions_only(&status) {
                return Err("no longer only has deleted files".to_string());
            }
            Tree::PartlyDeleted
        } else if copies_of_main_config(&status, agent_config, &c.path, main) {
            Tree::AgentConfig
        } else {
            return Err("now has uncommitted changes".to_string());
        };
        // `--force` deletes anything `status` cannot see.
        match self.git.hidden_changes(&c.path).map_err(err_text)? {
            Some(why) => Err(why),
            None => Ok(tree),
        }
    }

    /// Removes the worktree of `c` after checking it once more. Returns the
    /// repo it belonged to.
    fn remove_one(&self, ctx: &Ctx, in_use: &InUse, c: &Candidate) -> Result<PathBuf, String> {
        let canon = check_target(&c.path, ctx)?;
        ctx.refuse_kept(&canon)?;
        if in_use.contains(&c.path) {
            return Err("now in use by a running process".to_string());
        }
        // The submodule checks in `unsafe_to_inspect` and the status check below
        // stand in for git's own, which refuses every worktree with submodules.
        // Read before those checks: if submodules appear after it, plain
        // `worktree remove` refuses, so a late change cannot earn `--force`.
        // A partly deleted worktree, or one with only agent config, gets
        // `--force`, so it reads this again at the end.
        let stores = self.git.has_submodule_stores(&c.path).map_err(err_text)?;
        let partly_deleted = is_partly_deleted(c);
        if let Some(why) = self.git.unsafe_to_inspect(&c.path).map_err(err_text)? {
            return Err(why);
        }
        let repo = self.repo_of(&c.path).map_err(err_text)?;
        let tree = self.status_allows_removal(c, &ctx.not_activity, &repo)?;
        // Decided before the late checks: a worktree that was clean here and
        // gains agent config later is refused by plain `worktree remove`.
        let forced = partly_deleted || tree == Tree::AgentConfig;
        let wt = self.recheck(&repo, c, &canon)?;
        if partly_deleted {
            self.stale_after_passed(c, ctx)?;
        }
        if self.written_during_run(c, ctx, stores)? {
            return Err("changed since the run started".to_string());
        }
        self.head_unmoved(&wt)?;
        if forced {
            // `--force` turns off git's own check for changes, so this is
            // the last thing that can see one. It runs as late as it can.
            self.status_allows_removal(c, &ctx.not_activity, &repo)?;
            if self.git.has_submodule_stores(&c.path).map_err(err_text)? != stores {
                return Err("its submodule repositories changed".to_string());
            }
        }
        self.git
            .remove_worktree(&repo, &c.path, stores || forced)
            .map_err(err_text)?;
        if wt.branch.is_none() {
            // No branch holds a detached worktree's own commits. Logging HEAD
            // lets someone find it with `git fsck --lost-found` before gc.
            log::info!(
                "worktree {} had a detached HEAD at {}",
                c.path.display(),
                wt.head
            );
        }
        if let Err(e) = self.git.output(&repo, &["worktree", "prune"]) {
            log::warn!("{}: worktree prune failed: {e:#}", repo.display());
        }
        Ok(repo)
    }

    /// The `worktree-agent-*` branches of `repo` that are safe to delete, as
    /// (full ref name, tip) pairs. Only reads. A branch qualifies when no
    /// worktree has it checked out, a local branch outside the
    /// `worktree-agent-*` set holds its tip, and
    /// its newest reflog entry is at least `min_idle` before `now`. A branch
    /// without a reflog is kept, because its age is unknown. The age check
    /// keeps a branch Claude Code has just made for a new worktree.
    fn spent_agent_branches(&self, repo: &Path, now: SystemTime) -> Result<Vec<(String, String)>> {
        let checked_out: HashSet<String> = self
            .worktrees(repo)?
            .into_iter()
            .filter_map(|w| w.branch)
            .map(|b| format!("refs/heads/{b}"))
            .collect();
        let raw = self.git.output(
            repo,
            &[
                "for-each-ref",
                "--format=%(refname)%09%(objectname)%09%(symref)",
                AGENT_BRANCH_PATTERN,
            ],
        )?;
        let mut spent = Vec::new();
        for line in raw.lines() {
            let mut parts = line.split('\t');
            let (Some(name), Some(tip), Some("")) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if checked_out.contains(name) || !name.starts_with(AGENT_BRANCH_PREFIX) {
                continue;
            }
            let holders = self.git.output(
                repo,
                &[
                    "for-each-ref",
                    "--format=%(refname)",
                    "--contains",
                    tip,
                    "refs/heads/",
                ],
            )?;
            // Another agent branch does not count. Two of them at one
            // unmerged commit would each vouch for the other, and both go.
            if !holders.lines().any(|h| !h.starts_with(AGENT_BRANCH_PREFIX)) {
                continue;
            }
            let newest = self.git.output(
                repo,
                &["log", "-g", "-n1", "--date=unix", "--format=%gd", name],
            )?;
            let quiet = reflog_time(&newest)
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|idle| idle >= self.min_idle);
            if quiet {
                spent.push((name.to_string(), tip.to_string()));
            }
        }
        Ok(spent)
    }

    /// Deletes the spent agent branches of `repo`. Each delete names the tip
    /// it was judged at, so git refuses one that moved since. Failures are
    /// logged, because the worktree removal that led here already succeeded.
    fn sweep_agent_branches(&self, repo: &Path, now: SystemTime) {
        let spent = match self.spent_agent_branches(repo, now) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("{}: cannot list agent branches: {e:#}", repo.display());
                return;
            }
        };
        for (name, tip) in spent {
            match self.git.output(repo, &["update-ref", "-d", &name, &tip]) {
                // The tip is logged so `git branch <name> <tip>` can restore it.
                Ok(_) => log::info!("{}: deleted branch {name} at {tip}", repo.display()),
                Err(e) => log::warn!("{}: not deleting {name}: {e:#}", repo.display()),
            }
        }
    }
}

/// The time in a `log -g --date=unix --format=%gd` line, such as
/// `worktree-agent-x@{1577836800}`. `None` for an empty or unexpected line.
fn reflog_time(line: &str) -> Option<SystemTime> {
    let (_, rest) = line.trim_end().rsplit_once("@{")?;
    let secs: u64 = rest.strip_suffix('}')?.parse().ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
}

impl CleanupTask for GitWorktrees {
    fn id(&self) -> &'static str {
        "git_worktrees"
    }

    fn scan(&self, ctx: &Ctx) -> Result<Vec<Candidate>> {
        // Cleared first, so a scan that fails cannot show the last one's list.
        self.gitignore_lost
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        // Without a working in-use list nothing is safe to remove, so the scan fails.
        let in_use = (self.in_use)().context("checking which worktrees are in use")?;
        let mut lost = Vec::new();
        let mut found = Vec::new();
        let repos = find_repos(ctx);
        for repo in &repos {
            if ctx.stopped() {
                break;
            }
            match self.scan_repo(repo, ctx, &in_use, &mut lost) {
                Ok(mut f) => found.append(&mut f),
                Err(e) => log::warn!("{}: {e:#}", repo.display()),
            }
        }
        *self
            .gitignore_lost
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = lost;
        // Per-worktree reasons for skipping are at debug level; with many
        // worktrees they would otherwise flood the log on every scan.
        log::info!(
            "git_worktrees: {} candidate(s) in {} repo(s)",
            found.len(),
            repos.len()
        );
        let paths: Vec<PathBuf> = found.iter().map(|(p, _, _)| p.clone()).collect();
        let sizes = ctx.measure_all(&paths);
        Ok(found
            .into_iter()
            .zip(sizes)
            .map(|((path, reason, at), bytes)| Candidate {
                path,
                bytes,
                reason,
                estimate: Estimate::Exact,
                eligible_at: Some(at),
            })
            .collect())
    }

    fn run(&self, ctx: &Ctx, candidates: &[Candidate]) -> Report {
        let mut report = Report::default();
        let in_use = match (self.in_use)() {
            Ok(u) => u,
            Err(e) => {
                report.halted = Some(format!("cannot check which worktrees are in use: {e:#}"));
                return report;
            }
        };
        let mut swept = std::collections::BTreeSet::new();
        for c in candidates {
            if !ctx.volume_present() {
                report.halted = Some("the volume is no longer mounted".to_string());
                break;
            }
            match self.remove_one(ctx, &in_use, c) {
                Ok(repo) => {
                    swept.insert(repo);
                    log::info!("removed worktree {} ({} bytes)", c.path.display(), c.bytes);
                    report.removed.push(Removed {
                        path: c.path.clone(),
                        bytes: c.bytes,
                    });
                }
                Err(why) => {
                    log::warn!("not removing worktree {}: {why}", c.path.display());
                    report.failed.push((c.path.clone(), why));
                }
            }
        }
        if report.halted.is_none() {
            for repo in &swept {
                self.sweep_agent_branches(repo, ctx.now);
            }
        }
        report
    }

    /// Broken worktrees in this volume's roots, and worktrees the latest scan
    /// found with their `.gitignore` deleted. Only reads. Each is reported on
    /// the volume that holds it, so `ctx.roots` is searched, not
    /// `ctx.search_roots`, which spans every volume. The scan already limited
    /// the second kind to this volume.
    fn notices(&self, ctx: &Ctx) -> Vec<Notice> {
        let mut found: Vec<(PathBuf, &str, bool)> = folders_under(ctx, &ctx.roots)
            .filter_map(|e| {
                let message = broken_worktree(e.path())?;
                let deletable = surely_broken(e.path());
                Some((e.into_path(), message, deletable))
            })
            .collect();
        let lost = self
            .gitignore_lost
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        found.extend(lost.iter().map(|p| (p.clone(), GITIGNORE_LOST, false)));
        drop(lost);
        let paths: Vec<PathBuf> = found.iter().map(|(p, _, _)| p.clone()).collect();
        let sizes = ctx.measure_all(&paths);
        found
            .into_iter()
            .zip(sizes)
            .map(|((path, message, deletable), bytes)| Notice {
                path,
                bytes,
                message: message.to_string(),
                deletable,
            })
            .collect()
    }
}

/// The folders under `roots` that are worth searching for checkouts, until
/// the scan stops. Never follows symlinks.
fn folders_under<'a>(
    ctx: &'a Ctx,
    roots: &'a [PathBuf],
) -> impl Iterator<Item = walkdir::DirEntry> + 'a {
    roots
        .iter()
        .flat_map(move |root| {
            WalkDir::new(root)
                .follow_links(false)
                .max_depth(SEARCH_DEPTH)
                .into_iter()
                .filter_entry(move |e| {
                    e.depth() == 0
                        || (e.file_type().is_dir()
                            && !e
                                .file_name()
                                .to_str()
                                .is_some_and(|n| SKIP_DIRS.contains(&n))
                            && !ctx.exclude.is_match(e.path()))
                })
                .filter_map(|e| e.ok())
        })
        .take_while(move |_| !ctx.stopped())
}

/// Main repos (folders holding a `.git` directory) under the search roots.
/// Linked worktrees hold a `.git` file instead and are reached through their repo.
fn find_repos(ctx: &Ctx) -> Vec<PathBuf> {
    let mut repos: Vec<PathBuf> = folders_under(ctx, &ctx.search_roots)
        .filter(|e| std::fs::symlink_metadata(e.path().join(".git")).is_ok_and(|m| m.is_dir()))
        .map(walkdir::DirEntry::into_path)
        .collect();
    repos.sort();
    repos.dedup();
    repos
}

/// What to tell the user about `folder` if it is a broken worktree: its `.git`
/// file names a worktree record that does not exist. A folder that merely
/// cannot be read is not reported. The file is only read, and the paths it
/// names are only checked for existence, so a hostile one can do no harm. A
/// record on a drive that is not mounted is only out of reach, not gone.
pub(super) fn broken_worktree(folder: &Path) -> Option<&'static str> {
    let record = missing_record(folder)?;
    // `<git dir>/worktrees/<id>`, so two levels up is the repo's git dir.
    let git_dir = record.parent()?.parent()?;
    Some(if std::fs::symlink_metadata(git_dir).is_ok() {
        "broken git worktree: its repo no longer lists it. Picard never removes it on its own. Check it for work, then delete it"
    } else {
        "broken git worktree: its repo is gone. Picard never removes it on its own. Check it for work, then delete it"
    })
}

/// The worktree record `folder`'s `.git` file names, if it does not exist.
fn missing_record(folder: &Path) -> Option<PathBuf> {
    let contents = read_small_file(&folder.join(".git"), GIT_FILE_LIMIT).ok()??;
    let record = worktree_record(folder, &contents)?;
    if on_unmounted_volume(&record) {
        return None;
    }
    match std::fs::symlink_metadata(&record) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(record),
        _ => None,
    }
}

/// The stricter test behind Delete. `broken_worktree` only decides what to
/// list, and a healthy worktree whose repo is on an unplugged drive can pass
/// it. This also needs proof that the record is gone, not out of reach.
pub(super) fn surely_broken(folder: &Path) -> bool {
    missing_record(folder).is_some_and(|r| record_surely_gone(&r, Path::new("/Volumes")))
}

/// True unless `record` may only be out of reach: through a dangling symlink,
/// or on a drive under `volumes` that is not mounted. Both the path as written
/// and the place it really reaches are tested. A failed read counts against it.
fn record_surely_gone(record: &Path, volumes: &Path) -> bool {
    let record = lexically_normal(record);
    let Some(reaches) = deepest_existing(&record).and_then(|p| p.canonicalize().ok()) else {
        return false;
    };
    !on_unmounted_drive(&record, volumes) && !on_unmounted_drive(&reaches, volumes)
}

/// `path` with `.` and `..` worked out from the text alone.
fn lexically_normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The deepest ancestor of `path` that exists, which may be a dangling
/// symlink. `None` if a read fails for any reason but "not found".
fn deepest_existing(path: &Path) -> Option<&Path> {
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => return Some(ancestor),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    None
}

/// True if `path` sits in `<volumes>/<name>` and that folder is missing, or is
/// only a leftover folder. A mounted drive has its own device.
fn on_unmounted_drive(path: &Path, volumes: &Path) -> bool {
    let Some(name) = path
        .strip_prefix(volumes)
        .ok()
        .and_then(|rest| rest.components().next())
    else {
        return false;
    };
    match (
        std::fs::metadata(volumes),
        std::fs::metadata(volumes.join(name)),
    ) {
        (Ok(parent), Ok(drive)) => drive.dev() == parent.dev(),
        _ => true,
    }
}

/// The path a `.git` file names, if the file has the form a linked worktree's
/// does: `gitdir: <git dir>/worktrees/<id>`, with one id. A relative path
/// starts at `folder`. The contents are untrusted, so anything else gives
/// None. That includes a `\r`: Git writes none, and with CRLF the path would
/// end in `\r`, so the record of a healthy worktree would look missing.
fn worktree_record(folder: &Path, contents: &[u8]) -> Option<PathBuf> {
    let line = std::str::from_utf8(contents).ok()?.strip_suffix('\n')?;
    let target = Path::new(line.strip_prefix("gitdir: ")?);
    if line.contains(['\n', '\r']) || target.file_name().is_none() {
        return None;
    }
    let record = folder.join(target);
    let parent = record.parent()?;
    let shaped = parent.file_name() == Some(OsStr::new("worktrees"));
    (shaped && !is_submodule_repo(parent.parent()?)).then_some(record)
}

/// True if `path` is under `/Volumes/<name>` and nothing is there.
fn on_unmounted_volume(path: &Path) -> bool {
    let mut parts = path.components().map(|c| c.as_os_str());
    let (Some(_root), Some(volumes), Some(name)) = (parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    path.has_root()
        && volumes == "Volumes"
        && std::fs::symlink_metadata(Path::new("/Volumes").join(name)).is_err()
}

/// True if the `.git` file naming `<git_dir>/worktrees/<id>` is really a
/// submodule's. Git keeps those repositories in `<git dir>/modules`, and a
/// submodule can be called `worktrees/x`, so its `.git` file can look like a
/// worktree's.
///
/// A `git_dir` that is a repository settles it: this is a worktree of that
/// repo, even a submodule's own at `.git/modules/sub`. Otherwise the path
/// decides. It is a submodule's if `git_dir` is itself a `modules` folder, or
/// if `modules` follows a git dir, or follows a repository of any name, such
/// as a bare repo. A repo in a folder called `modules` is not one of these,
/// because that folder comes before the git dir.
fn is_submodule_repo(git_dir: &Path) -> bool {
    if is_git_store(git_dir) {
        return false;
    }
    let is_modules = |p: &Path| p.file_name() == Some(OsStr::new("modules"));
    let is_git_name = |c: &OsStr| c.to_str().is_some_and(|n| n.ends_with(".git"));
    let after_a_git_dir = git_dir
        .components()
        .map(|c| c.as_os_str())
        .skip_while(|c| !is_git_name(c))
        .any(|c| c == "modules");
    is_modules(git_dir)
        || after_a_git_dir
        || git_dir
            .ancestors()
            .any(|a| is_modules(a) && a.parent().is_some_and(is_git_store))
}

/// True if any file under `dir` was modified after `since`, or if any part
/// of it cannot be read. Unlike `newest_mtime`, which estimates idleness,
/// this guards a removal: it has no depth limit and fails closed. With
/// `skip_build`, regenerable build folders and `.git` are not walked, as in
/// the scan. Finder's `.DS_Store` never counts as work.
pub(super) fn written_since(dir: &Path, since: SystemTime, skip_build: bool) -> bool {
    WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !skip_build || !is_skipped(e.path(), &[]))
        .any(|entry| match entry {
            Err(e) => {
                log::debug!("{}: cannot check for recent writes: {e}", dir.display());
                true
            }
            Ok(e) if e.file_type().is_dir() || e.file_name() == FINDER_METADATA => false,
            Ok(e) => e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .is_none_or(|modified| modified > since),
        })
}

/// True if `status`, from `SAFETY_STATUS`, lists at least one deleted tracked
/// file and nothing else. Anything else, even a line this does not expect,
/// makes it false, because `--force` would delete whatever that line stands
/// for. ` D` is deleted from the worktree and still in the index, so staged
/// changes never match. Git quotes a path that holds a newline, so each line
/// is one entry.
fn deletions_only(status: &str) -> bool {
    !status.is_empty() && status.lines().all(|line| line.starts_with(" D "))
}

/// Ends the candidate reason of a worktree that holds only agent config.
const AGENT_CONFIG_NOTE: &str = ", holds only agent config";

/// The paths `status`, from `SAFETY_STATUS`, lists if it lists at least one
/// entry and each is an untracked file whose path starts with one of
/// `names`, such as `?? .claude/rules/a.md` or `?? CLAUDE.md`. `names` are
/// single file and folder names (`activity_ignore`). A path ending in `/` is
/// a nested repo or worktree, which git lists as a folder rather than its
/// files, so it never matches. Neither does a quoted path, which this does
/// not unquote. None if any line fails.
fn untracked_agent_paths<'a>(status: &'a str, names: &[String]) -> Option<Vec<&'a str>> {
    let config_path = |line: &'a str| {
        line.strip_prefix("?? ").filter(|path| {
            !path.starts_with('"')
                && !path.ends_with('/')
                && path
                    .split('/')
                    .next()
                    .is_some_and(|top| names.iter().any(|n| n == top))
        })
    };
    let paths: Option<Vec<&str>> = status.lines().map(config_path).collect();
    paths.filter(|p| !p.is_empty())
}

/// True if every entry `status` lists is untracked agent config (see
/// `untracked_agent_paths`) and has a copy in `main`, the main checkout:
/// the same path with the same content. Reads both files.
fn copies_of_main_config(status: &str, names: &[String], worktree: &Path, main: &Path) -> bool {
    untracked_agent_paths(status, names).is_some_and(|paths| {
        paths
            .iter()
            .all(|rel| same_entry(worktree, main, Path::new(rel)))
    })
}

/// True if `rel` in checkout `a_root` and `rel` in checkout `b_root` are
/// both regular files with the same bytes, or both symlinks to the same
/// place. Symlinks are not followed. Two link targets are the same if they
/// are equal, or if each points to the same path inside its own checkout:
/// Automatic links `.claude/skills/x` to `<checkout>/.agents/skills/x` with
/// an absolute path. Anything else, or an entry that cannot be read, is false.
fn same_entry(a_root: &Path, b_root: &Path, rel: &Path) -> bool {
    let (a, b) = (a_root.join(rel), b_root.join(rel));
    let (Ok(ma), Ok(mb)) = (std::fs::symlink_metadata(&a), std::fs::symlink_metadata(&b)) else {
        return false;
    };
    if ma.file_type().is_symlink() && mb.file_type().is_symlink() {
        let (Ok(ta), Ok(tb)) = (std::fs::read_link(&a), std::fs::read_link(&b)) else {
            return false;
        };
        // The link's own path is kept, so resolve its folder: `/var` and
        // `/private/var` name the same checkout. The link is not followed.
        let inside = |target: &Path, root: &Path| {
            target
                .strip_prefix(root)
                .map(Path::to_path_buf)
                .ok()
                .or_else(|| {
                    let folder = target.parent()?.canonicalize().ok()?;
                    let resolved = folder.join(target.file_name()?);
                    let root = root.canonicalize().ok()?;
                    resolved.strip_prefix(root).map(Path::to_path_buf).ok()
                })
        };
        return ta == tb
            || matches!(
                (inside(&ta, a_root), inside(&tb, b_root)),
                (Some(ra), Some(rb)) if ra == rb
            );
    }
    if !(ma.is_file() && mb.is_file()) || ma.len() != mb.len() {
        return false;
    }
    matches!((std::fs::read(&a), std::fs::read(&b)), (Ok(da), Ok(db)) if da == db)
}

/// What to tell the user about a worktree `lost_its_gitignore` matches.
const GITIGNORE_LOST: &str = "partly deleted git worktree: its .gitignore is gone, so Picard cannot tell ignored files from new work. Picard will not remove it. Check it for work, then delete it yourself";

/// True if `status`, from `SAFETY_STATUS`, shows the root `.gitignore` deleted,
/// other tracked files deleted and at least one untracked entry. A removal
/// that stops part way can leave this. With the `.gitignore` gone, ignored
/// folders show as untracked, so `deletions_only` is false and the worktree is
/// kept. Those entries could also be new work, so this only reports it.
fn lost_its_gitignore(status: &str) -> bool {
    let is_lost = |line: &str| line == " D .gitignore";
    let is_untracked = |line: &str| line.starts_with("?? ");
    status.lines().any(is_lost)
        && status.lines().any(is_untracked)
        && status
            .lines()
            .all(|line| line.starts_with(" D ") || is_untracked(line))
}

/// True if `c` was found partly deleted by a scan.
fn is_partly_deleted(c: &Candidate) -> bool {
    c.reason.starts_with(Wait::PartlyDeleted.prefix())
}

/// The newest change under `dir` that left a trace, or None if `dir` cannot
/// be read. `newest_mtime` skips folders, so it cannot see a deletion, and a
/// worktree with no files left has no file mtime at all. Deleting a file does
/// change its folder's mtime, so folders count here, however deep. Finder
/// also touches folders, which can only make a worktree wait longer.
fn last_change(dir: &Path, not_activity: &[String]) -> Option<SystemTime> {
    let folders = WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_skipped(e.path(), &[]))
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_dir())
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max()?;
    Some(newest_mtime(dir, not_activity).map_or(folders, |files| files.max(folders)))
}

/// The branch a reflog line belongs to, if the line records a `merge` that
/// moved the branch to `head`. Lines are `<commit>\t<ref>@{<n>}\t<subject>`.
/// Git refuses `@{` in branch names, so the last one ends the name.
fn reflog_merge_branch<'a>(line: &'a str, head: &str) -> Option<&'a str> {
    let mut fields = line.splitn(3, '\t');
    let (id, selector, subject) = (fields.next()?, fields.next()?, fields.next()?);
    if id != head || !subject.starts_with("merge ") {
        return None;
    }
    let (name, _) = selector.strip_prefix("refs/heads/")?.rsplit_once("@{")?;
    Some(name)
}

/// The commit ids in `git rev-list --parents` output, newest first, or the
/// id of a merge among them. Each line is a commit id followed by its
/// parents' ids.
fn non_merge_commits(raw: &str) -> Result<Vec<&str>, &str> {
    let mut ids = Vec::new();
    for line in raw.lines() {
        let mut fields = line.split_whitespace();
        let Some(id) = fields.next() else { continue };
        if fields.count() > 1 {
            return Err(id);
        }
        ids.push(id);
    }
    Ok(ids)
}

/// The commits a HEAD reflog shows were made in the worktree, newest first,
/// each once. Lines are `<commit>\t<message>`, from `log --walk-reflogs
/// --format=%H%x09%gs`, newest first. Each entry's commit is the one HEAD
/// moved to.
///
/// `git worktree add` writes an entry with an empty message. So does
/// plumbing such as `git update-ref HEAD` without `-m`, which can point HEAD
/// at a commit it just made. An empty message counts as a movement only for
/// a commit in `created`, the commits the worktree was created at.
fn made_here<'a>(raw: &'a str, created: &HashSet<String>) -> Result<Vec<&'a str>> {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for line in raw.lines() {
        let Some((id, message)) = line.split_once('\t') else {
            anyhow::bail!("git log --walk-reflogs printed {line:?}");
        };
        let creation = message.is_empty() && created.contains(id);
        if !creation && !only_moved(message) && seen.insert(id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The commits that entries of a raw reflog file created the ref at: those
/// with an old value of all zeros and an empty message, as `git worktree
/// add` writes them. Plumbing that writes an empty message records the
/// commit HEAD left as the old value, so it never matches, even after the
/// creation entry has expired. Each line is `<old> <new> <name> <<email>>
/// <time> <tz>`, then a tab and the message when there is one. A line that
/// does not parse is left out, so an empty message on it counts as a commit
/// made here.
fn creation_ids(raw: &str) -> HashSet<&str> {
    let is_id = |s: &str| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit());
    raw.lines()
        .filter_map(|line| {
            let (head, message) = line.split_once('\t').unwrap_or((line, ""));
            let mut fields = head.split(' ');
            let (old, new) = (fields.next()?, fields.next()?);
            let created = message.is_empty()
                && is_id(old)
                && old.bytes().all(|b| b == b'0')
                && is_id(new)
                && new.len() == old.len();
            created.then_some(new)
        })
        .collect()
}

/// True if a HEAD reflog message shows HEAD only moved to a commit that
/// already existed. A merge or pull that fast-forwards made no commit.
fn only_moved(message: &str) -> bool {
    ONLY_MOVED.iter().any(|m| message.starts_with(m))
        || ((message.starts_with("merge ") || message.starts_with("pull"))
            && message.ends_with(": Fast-forward"))
}

/// The contents of the plain file at `path`, or None when it is not a plain
/// file or holds more than `limit` bytes. The file is opened once, without
/// following a symlink and without blocking on a FIFO, and the checks run on
/// that handle, so the file cannot be swapped between the check and the
/// read. Reading stops one byte past `limit`, so a file that grows during
/// the read cannot use more memory than that.
fn read_small_file(path: &Path, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > limit {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    let within = u64::try_from(bytes.len()).is_ok_and(|n| n <= limit);
    Ok(within.then_some(bytes))
}

/// The commits that `git rev-list --cherry-mark` marks `=`, because the other
/// side holds a patch-equivalent copy. Each line is the mark and a commit id.
/// Any other line is skipped, so output this does not expect can only make a
/// match fail.
fn patch_equivalent(raw: &str) -> HashSet<&str> {
    raw.lines().filter_map(|l| l.strip_prefix('=')).collect()
}

/// Why two of `ids` share a patch id in `git patch-id` output, if any do.
/// Each line is a patch id and a commit id. A commit with no line has no
/// diff, so two such commits make the same, empty, change. Output this does
/// not expect is a reason too, so it can only make a match fail.
fn repeated_patch(ids: &[&str], raw: &str) -> Option<String> {
    let given: HashSet<&str> = ids.iter().copied().collect();
    let mut by_patch: HashMap<&str, &str> = HashMap::new();
    let mut patched: HashSet<&str> = HashSet::new();
    for line in raw.lines() {
        let Some((patch, commit)) = line.split_once(' ') else {
            return Some(format!("git patch-id printed {line:?}"));
        };
        if !given.contains(commit) {
            return Some(format!(
                "git patch-id printed a commit it was not given: {commit}"
            ));
        }
        if let Some(first) = by_patch.insert(patch, commit) {
            return Some(format!("commits {first} and {commit} make the same change"));
        }
        patched.insert(commit);
    }
    let mut empty = ids.iter().filter(|id| !patched.contains(*id));
    match (empty.next(), empty.next()) {
        (Some(a), Some(b)) => Some(format!("commits {a} and {b} both change nothing")),
        _ => None,
    }
}

/// The full ref names in `for-each-ref` output made with `REF_FORMAT`,
/// leaving out symbolic refs. A symbolic ref under `refs/heads` is another
/// name for some ref, such as the worktree's own branch, a remote-tracking
/// branch or a worktree's HEAD, so it holds nothing of its own.
fn branch_refs(raw: &str) -> Result<Vec<&str>> {
    let mut refs = Vec::new();
    for line in raw.lines() {
        match line.split_once('\t') {
            Some((name, "")) => refs.push(name),
            Some(_) => {}
            None => return Err(anyhow!("git for-each-ref printed {line:?}")),
        }
    }
    Ok(refs)
}

fn format_idle(idle: Duration) -> String {
    let mins = idle.as_secs() / 60;
    match mins {
        0..=59 => format!("{mins} min"),
        60..=2879 => format!("{} h", mins / 60),
        _ => format!("{} days", mins / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::super::notice_actions::check_with_in_use;
    use super::super::test_support::{Fixture, assert_near, git_with_hook};
    use super::*;
    use std::process::Command;

    /// Git for fixture setup, isolated from the user's global config so
    /// commit signing or hooks cannot interfere.
    fn git_command(dir: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=t@example.com"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            // A commit otherwise starts a detached `git maintenance` that can
            // add and remove files in .git while Fixture::age walks the repo.
            .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null");
        cmd
    }

    /// Runs git for fixture setup and returns whether it succeeded, for a
    /// step that is meant to stop part way, such as a conflicted merge.
    fn git_ok(dir: &Path, args: &[&str]) -> bool {
        git_command(dir, args).output().unwrap().status.success()
    }

    /// Runs git for fixture setup and returns its stdout. Fails the test if
    /// git fails.
    fn git(dir: &Path, args: &[&str]) -> String {
        let out = git_command(dir, args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn commit(dir: &Path, file: &str) {
        std::fs::write(dir.join(file), file).unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-qm", file]);
    }

    /// A repo at `root/repo` with one commit on main.
    fn repo(fx: &Fixture) -> PathBuf {
        let r = fx.root.join("repo");
        std::fs::create_dir_all(&r).unwrap();
        git(&r, &["init", "-q"]);
        commit(&r, "README");
        r
    }

    /// Adds a worktree at `repo/.claude/worktrees/<name>` on a new branch.
    fn worktree(repo: &Path, name: &str) -> PathBuf {
        let p = repo.join(".claude/worktrees").join(name);
        git(
            repo,
            &["worktree", "add", "-q", "-b", name, p.to_str().unwrap()],
        );
        p
    }

    fn days(n: u64) -> Duration {
        Duration::from_secs(n * 86_400)
    }

    fn task(stale_days: u64, in_use: Vec<PathBuf>) -> GitWorktrees {
        let used = InUse::from_cwds(in_use);
        GitWorktrees::new(
            GitCmd::default(),
            days(stale_days),
            Duration::from_secs(30 * 60),
            Arc::new(move || Ok(used.clone())),
        )
    }

    fn names(found: &[Candidate]) -> Vec<String> {
        let mut v: Vec<String> = found
            .iter()
            .map(|c| c.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn age(fx: &Fixture, wt: &Path, days: u64) {
        let rel = wt
            .strip_prefix(&fx.root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        fx.age(&rel, days);
    }

    /// Real git, except that `worktree remove` starts a second late.
    fn git_slow_to_remove(dir: &Path) -> GitCmd {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("slow-remove-git");
        let script = "#!/bin/sh\n\
            for a in \"$@\"; do [ \"$a\" = remove ] && sleep 1; done\n\
            exec git \"$@\"\n";
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        GitCmd::new(path, std::env::var("PATH").unwrap())
    }

    /// `remove_one` must use the removal limit, whatever `GitCmd` offers.
    #[test]
    fn removing_a_worktree_runs_under_the_removal_limit() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "done");
        git(&r, &["branch", "other", "done"]);
        age(&fx, &wt, 1);
        let used = InUse::from_cwds(vec![]);
        let t = GitWorktrees::new(
            git_slow_to_remove(fx.dir.path())
                .with_limits(Duration::from_secs(60), Duration::from_millis(100)),
            days(14),
            Duration::from_secs(30 * 60),
            Arc::new(move || Ok(used.clone())),
        );
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["done"]);
        let report = t.run(&ctx, &found);
        assert!(report.failed[0].1.contains("timed out"), "{report:?}");
        assert!(wt.exists());
    }

    #[test]
    fn merged_clean_idle_worktree_is_removed_and_branch_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "done");
        commit(&wt, "feature");
        git(&r, &["merge", "-q", "--ff-only", "done"]);
        age(&fx, &wt, 1);

        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["done"]);
        // The fast-forward left a `merge` entry in main's reflog.
        assert!(
            found[0]
                .reason
                .starts_with("merged into main (reflog), idle"),
            "{}",
            found[0].reason
        );

        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");
        assert!(!wt.exists());
        assert!(
            git(&r, &["branch", "--list", "done"]).contains("done"),
            "branch must survive"
        );
    }

    /// Runs git for fixture setup with an old date, so ref updates it makes
    /// get reflog entries from 2020.
    fn git_in_2020(dir: &Path, args: &[&str]) -> String {
        let out = git_command(dir, args)
            .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn removing_a_worktree_deletes_only_spent_agent_branches() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "done");
        git(&r, &["branch", "other", "done"]);
        age(&fx, &wt, 1);

        git_in_2020(&r, &["branch", "worktree-agent-spent"]);
        git_in_2020(&r, &["branch", "keep-me"]);
        git(&r, &["branch", "worktree-agent-new"]);
        let own = git(
            &r,
            &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "own"],
        );
        git_in_2020(
            &r,
            &["update-ref", "refs/heads/worktree-agent-own", own.trim()],
        );
        // Two agent branches at one commit that no other branch holds.
        git_in_2020(
            &r,
            &["update-ref", "refs/heads/worktree-agent-twin", own.trim()],
        );
        let live = r.join(".claude/worktrees/agent-live");
        git_in_2020(
            &r,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "worktree-agent-live",
                live.to_str().unwrap(),
            ],
        );

        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["done"]);
        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");

        let left = git(&r, &["branch", "--format=%(refname:short)"]);
        let mut left: Vec<&str> = left.lines().collect();
        left.sort_unstable();
        assert_eq!(
            left,
            vec![
                "done",
                "keep-me",
                "main",
                "other",
                "worktree-agent-live",
                "worktree-agent-new",
                "worktree-agent-own",
                "worktree-agent-twin",
            ]
        );
    }

    #[test]
    fn agent_branches_stay_when_no_worktree_is_removed() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        git_in_2020(&r, &["branch", "worktree-agent-spent"]);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let report = t.run(&ctx, &[]);
        assert!(report.removed.is_empty());
        assert!(git(&r, &["branch", "--list", "worktree-agent-spent"]).contains("spent"));
    }

    #[test]
    fn reflog_time_reads_unix_dates() {
        assert_eq!(
            reflog_time("worktree-agent-x@{1577836800}\n"),
            Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_577_836_800))
        );
        assert_eq!(reflog_time(""), None);
        assert_eq!(reflog_time("worktree-agent-x@{2 days ago}"), None);
    }

    /// A worktree on a branch that `main` also holds, aged 20 days, with
    /// one tracked file deleted and every folder aged again afterwards. The
    /// idle time then comes from the fixture, as it would after 20 quiet days.
    fn partly_deleted(fx: &Fixture, r: &Path, name: &str) -> PathBuf {
        commit(r, "other");
        let wt = worktree(r, name);
        std::fs::remove_file(wt.join("other")).unwrap();
        age(fx, &wt, 20);
        wt
    }

    #[test]
    fn partly_deleted_worktree_waits_for_stale_after_and_then_goes() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = partly_deleted(&fx, &r, "half");
        let ctx = fx.ctx();
        assert!(task(30, vec![]).scan(&ctx).unwrap().is_empty());

        let t = task(14, vec![]);
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["half"]);
        assert!(
            found[0].reason.starts_with("partly deleted, idle 20 days"),
            "{}",
            found[0].reason
        );
        assert_near(
            found[0].eligible_at.unwrap(),
            SystemTime::now() - days(20) + days(14),
        );
        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");
        assert!(!wt.exists());
        assert!(
            git(&r, &["branch", "--list", "half"]).contains("half"),
            "branch must survive"
        );
    }

    /// Done worktrees normally go after `min_idle`, which is a day here. A
    /// person may be deleting these files on purpose, so this one must not.
    #[test]
    fn a_done_partly_deleted_worktree_never_goes_at_min_idle() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = partly_deleted(&fx, &r, "half");
        age(&fx, &wt, 1);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    /// File mtimes alone would call this worktree 20 days idle, though
    /// someone deleted a file in it a moment ago.
    #[test]
    fn a_deletion_just_now_counts_as_activity_in_a_partly_deleted_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        commit(&r, "second");
        let wt = partly_deleted(&fx, &r, "half");
        std::fs::remove_file(wt.join("second")).unwrap();
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    /// The same deletion moves the moment it becomes eligible: a scan with a
    /// clock 15 days ahead finds it due 14 days after the deletion.
    #[test]
    fn a_deletion_just_now_makes_a_partly_deleted_worktree_eligible_later() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        commit(&r, "second");
        let wt = partly_deleted(&fx, &r, "half");
        std::fs::remove_file(wt.join("second")).unwrap();
        let mut ctx = fx.ctx();
        ctx.now += days(15);
        let found = task(14, vec![]).scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["half"]);
        assert_near(found[0].eligible_at.unwrap(), SystemTime::now() + days(14));
    }

    /// With `min_idle` above `stale_after`, a done worktree is offered at
    /// `stale_after`, so that is when it becomes eligible.
    #[test]
    fn a_done_worktree_with_min_idle_above_stale_after_is_eligible_at_stale_after() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "done");
        git(&r, &["branch", "other", "done"]);
        age(&fx, &wt, 2);
        let used = InUse::from_cwds(vec![]);
        let hour = Duration::from_secs(3_600);
        let t = GitWorktrees::new(
            GitCmd::default(),
            hour,
            days(1),
            Arc::new(move || Ok(used.clone())),
        );
        let found = t.scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["done"]);
        assert_near(
            found[0].eligible_at.unwrap(),
            SystemTime::now() - days(2) + hour,
        );
    }

    /// With no file left there is no file mtime. It must still be found.
    #[test]
    fn a_worktree_with_every_file_deleted_is_found() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = partly_deleted(&fx, &r, "half");
        std::fs::remove_file(wt.join("README")).unwrap();
        age(&fx, &wt, 20);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["half"]);
    }

    #[test]
    fn a_deletion_alongside_an_edit_is_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = partly_deleted(&fx, &r, "half");
        std::fs::write(wt.join("README"), "edited").unwrap();
        age(&fx, &wt, 20);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    #[test]
    fn a_deletion_alongside_an_untracked_file_is_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = partly_deleted(&fx, &r, "half");
        std::fs::write(wt.join("notes"), "mine").unwrap();
        age(&fx, &wt, 20);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    #[test]
    fn a_staged_deletion_is_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = partly_deleted(&fx, &r, "half");
        git(&wt, &["rm", "-q", "README"]);
        age(&fx, &wt, 20);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    #[test]
    fn a_deletion_on_a_commit_no_branch_holds_is_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = fx.root.join("repo/.claude/worktrees/detached");
        git(
            &r,
            &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()],
        );
        commit(&wt, "only-here");
        std::fs::remove_file(wt.join("only-here")).unwrap();
        age(&fx, &wt, 60);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    /// A deletion leaves no file behind, so only the wait can catch one made
    /// after the scan.
    #[test]
    fn a_deletion_after_the_scan_restarts_the_wait() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        commit(&r, "second");
        let wt = partly_deleted(&fx, &r, "half");
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["half"]);
        std::fs::remove_file(wt.join("second")).unwrap();
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(
            report.failed[0].1,
            "changed too recently, so it waits for stale_after"
        );
        assert!(wt.exists());
    }

    /// `--force` deletes the store with the worktree, unchecked.
    #[test]
    fn a_submodule_store_that_appears_late_stops_a_forced_removal() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = partly_deleted(&fx, &r, "half");
        let armed = fx.dir.path().join("armed");
        let store = r.join(".git/worktrees/half/modules/lib");
        let make = format!("mkdir -p '{}'", store.display());
        let used = InUse::from_cwds(vec![]);
        let t = GitWorktrees::new(
            git_with_hook(fx.dir.path(), "status", 2, &armed, &make),
            days(14),
            Duration::from_secs(30 * 60),
            Arc::new(move || Ok(used.clone())),
        );
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["half"]);
        std::fs::write(&armed, "").unwrap();
        let report = t.run(&ctx, &found);
        assert_eq!(report.failed[0].1, "its submodule repositories changed");
        assert!(wt.exists());
        assert!(store.exists());
    }

    /// A worktree with an ignored `target` and its `.gitignore` deleted, as a
    /// removal that stopped part way can leave it.
    fn lost_gitignore(fx: &Fixture, r: &Path) -> PathBuf {
        std::fs::write(r.join(".gitignore"), "target/\n").unwrap();
        git(r, &["add", "."]);
        git(r, &["commit", "-qm", "ignore target"]);
        let wt = worktree(r, "half");
        std::fs::create_dir(wt.join("target")).unwrap();
        std::fs::write(wt.join("target/out"), "built").unwrap();
        std::fs::remove_file(wt.join(".gitignore")).unwrap();
        age(fx, &wt, 60);
        wt
    }

    #[test]
    fn a_worktree_that_lost_its_gitignore_is_reported_and_never_a_candidate() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = lost_gitignore(&fx, &r);
        let t = task(1, vec![]);
        let ctx = fx.ctx();
        assert!(t.scan(&ctx).unwrap().is_empty());
        let notices = t.notices(&ctx);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert_eq!(notices[0].path, wt.canonicalize().unwrap());
        assert!(notices[0].message.contains(".gitignore is gone"));
        assert!(!notices[0].deletable);
        let refused = check_with_in_use(&wt, &ctx, vec![]).unwrap_err();
        assert_eq!(refused, "is not a broken worktree");
        assert!(wt.exists());
    }

    /// The list belongs to the latest scan.
    #[test]
    fn a_fixed_worktree_leaves_the_notices_at_the_next_scan() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = lost_gitignore(&fx, &r);
        let t = task(1, vec![]);
        let ctx = fx.ctx();
        t.scan(&ctx).unwrap();
        std::fs::remove_dir_all(wt.join("target")).unwrap();
        t.scan(&ctx).unwrap();
        assert_eq!(t.notices(&ctx), vec![]);
    }

    #[test]
    fn a_failed_scan_shows_no_notices_from_the_scan_before_it() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        lost_gitignore(&fx, &r);
        let broken = Arc::new(AtomicBool::new(false));
        let lsof_broken = Arc::clone(&broken);
        let t = GitWorktrees::new(
            GitCmd::default(),
            days(1),
            Duration::from_secs(30 * 60),
            Arc::new(move || {
                if lsof_broken.load(Ordering::SeqCst) {
                    anyhow::bail!("lsof broke");
                }
                Ok(InUse::from_cwds(vec![]))
            }),
        );
        let ctx = fx.ctx();
        t.scan(&ctx).unwrap();
        assert_eq!(t.notices(&ctx).len(), 1);
        broken.store(true, Ordering::SeqCst);
        assert!(t.scan(&ctx).is_err());
        assert_eq!(t.notices(&ctx), vec![]);
    }

    #[test]
    fn reads_a_lost_gitignore_from_status() {
        assert!(lost_its_gitignore(" D .gitignore\n?? target/out\n"));
        assert!(lost_its_gitignore(" D a\n D .gitignore\n?? b\n?? c\n"));
        for other in [
            "",
            " D .gitignore\n",
            "?? a\n",
            " D a\n?? b\n",
            " D sub/.gitignore\n?? b\n",
            "D  .gitignore\n?? b\n",
            " D .gitignore\n M a\n?? b\n",
            " D .gitignore\nA  a\n?? b\n",
        ] {
            assert!(!lost_its_gitignore(other), "{other:?}");
        }
    }

    #[test]
    fn a_change_between_scan_and_removal_keeps_a_partly_deleted_worktree() {
        let edit = |wt: &Path| std::fs::write(wt.join("README"), "edited").unwrap();
        let add = |wt: &Path| std::fs::write(wt.join("notes"), "mine").unwrap();
        for change in [&edit as &dyn Fn(&Path), &add] {
            let fx = Fixture::new(&[]);
            let r = repo(&fx);
            let wt = partly_deleted(&fx, &r, "half");
            let t = task(14, vec![]);
            let ctx = fx.ctx();
            let found = t.scan(&ctx).unwrap();
            assert_eq!(names(&found), vec!["half"]);
            change(&wt);
            age(&fx, &wt, 20);
            let report = t.run(&ctx, &found);
            assert!(report.removed.is_empty(), "{report:?}");
            assert_eq!(report.failed[0].1, "no longer only has deleted files");
            assert!(wt.exists());
        }
    }

    /// An edit made after every other check must still stop the `--force`.
    #[test]
    fn the_last_status_before_a_forced_removal_stops_it() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = partly_deleted(&fx, &r, "half");
        let armed = fx.dir.path().join("armed");
        let edit = format!("echo edited > '{}'", wt.join("README").display());
        let used = InUse::from_cwds(vec![]);
        let t = GitWorktrees::new(
            git_with_hook(fx.dir.path(), "status", 2, &armed, &edit),
            days(14),
            Duration::from_secs(30 * 60),
            Arc::new(move || Ok(used.clone())),
        );
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["half"]);
        std::fs::write(&armed, "").unwrap();
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(report.failed[0].1, "no longer only has deleted files");
        assert_eq!(
            std::fs::read_to_string(wt.join("README")).unwrap(),
            "edited\n"
        );
    }

    /// A worktree at `repo/.claude/worktrees/<name>` that its repo no longer
    /// knows, as a failed removal leaves it.
    fn broken(fx: &Fixture, r: &Path, name: &str) -> PathBuf {
        let wt = worktree(r, name);
        fx.file(&format!("repo/.claude/worktrees/{name}/target/out"), 5_000);
        std::fs::remove_dir_all(r.join(".git/worktrees").join(name)).unwrap();
        wt
    }

    #[test]
    fn a_broken_worktree_is_reported_and_never_a_candidate() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = broken(&fx, &r, "stuck");
        age(&fx, &wt, 60);
        let t = task(1, vec![]);
        let ctx = fx.ctx();
        assert!(t.scan(&ctx).unwrap().is_empty());
        let notices = t.notices(&ctx);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert_eq!(notices[0].path, wt.canonicalize().unwrap());
        assert!(notices[0].bytes >= 5_000, "{}", notices[0].bytes);
        assert!(notices[0].message.contains("no longer lists it"));
        assert!(notices[0].deletable);
        assert_eq!(
            check_with_in_use(&wt, &ctx, vec![]).unwrap(),
            wt.canonicalize().unwrap()
        );
    }

    #[test]
    fn a_git_file_with_crlf_is_never_reported_broken() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let healthy = worktree(&r, "healthy");
        let gone = broken(&fx, &r, "gone");
        for wt in [&healthy, &gone] {
            let line = std::fs::read_to_string(wt.join(".git")).unwrap();
            let crlf = line.replace('\n', "\r\n");
            std::fs::write(wt.join(".git"), crlf).unwrap();
            assert_eq!(broken_worktree(wt), None, "{}", wt.display());
            assert!(!surely_broken(wt), "{}", wt.display());
        }
    }

    #[test]
    fn a_record_behind_a_dangling_symlink_is_listed_but_not_deletable() {
        let fx = Fixture::new(&[]);
        let wt = fx
            .file("stuck/work.txt", 10)
            .parent()
            .unwrap()
            .to_path_buf();
        let link = fx.root.join("link");
        std::os::unix::fs::symlink(fx.root.join("unplugged"), &link).unwrap();
        let line = format!("gitdir: {}/.git/worktrees/stuck\n", link.display());
        std::fs::write(wt.join(".git"), line).unwrap();
        let notices = task(1, vec![]).notices(&fx.ctx());
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(!notices[0].deletable);
        let refused = check_with_in_use(&wt, &fx.ctx(), vec![]).unwrap_err();
        assert!(refused.contains("not mounted"), "{refused}");
    }

    #[test]
    fn a_relative_record_is_judged_where_it_really_points() {
        let fx = Fixture::new(&[]);
        let volumes = fx.dir.path().canonicalize().unwrap().join("Volumes");
        std::fs::create_dir_all(volumes.join("Ext")).unwrap();
        let record = volumes.join("Other/../Ext/repo/.git/worktrees/x");
        assert!(!record_surely_gone(&record, &volumes));
    }

    #[test]
    fn a_leftover_folder_in_volumes_is_not_a_mounted_drive() {
        let fx = Fixture::new(&[]);
        let volumes = fx.dir.path().canonicalize().unwrap().join("Volumes");
        std::fs::create_dir_all(volumes.join("Ext")).unwrap();
        let record = |name: &str| volumes.join(name).join("repo/.git/worktrees/x");
        assert!(!record_surely_gone(&record("Ext"), &volumes));
        assert!(!record_surely_gone(&record("Missing"), &volumes));
    }

    #[test]
    fn a_link_into_a_leftover_folder_is_not_a_mounted_drive() {
        let fx = Fixture::new(&[]);
        let base = fx.dir.path().canonicalize().unwrap();
        let volumes = base.join("Volumes");
        std::fs::create_dir_all(volumes.join("Ext")).unwrap();
        std::os::unix::fs::symlink(volumes.join("Ext"), base.join("link")).unwrap();
        let record = base.join("link/repo/.git/worktrees/x");
        assert!(!record_surely_gone(&record, &volumes));
    }

    /// `/dev` has its own device, as a mounted drive does.
    #[test]
    fn a_record_on_a_mounted_drive_or_the_startup_disk_is_surely_gone() {
        let fx = Fixture::new(&[]);
        let base = fx.dir.path().canonicalize().unwrap();
        let volumes = base.join("Volumes");
        std::fs::create_dir_all(&volumes).unwrap();
        std::os::unix::fs::symlink("/dev", volumes.join("Ext")).unwrap();
        let on_drive = volumes.join("Ext/no-such-repo/.git/worktrees/x");
        assert!(record_surely_gone(&on_drive, &volumes));
        let on_disk = base.join("repo/.git/worktrees/x");
        assert!(record_surely_gone(&on_disk, &volumes));
    }

    #[test]
    fn a_broken_worktree_of_a_deleted_repo_says_the_repo_is_gone() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "orphan");
        let moved = fx.root.join("orphan");
        std::fs::rename(&wt, &moved).unwrap();
        std::fs::remove_dir_all(&r).unwrap();
        let notices = task(1, vec![]).notices(&fx.ctx());
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert_eq!(notices[0].path, moved.canonicalize().unwrap());
        assert!(notices[0].message.contains("its repo is gone"));
    }

    /// A worktree of a submodule lives in `.git/modules/sub/worktrees/x`.
    #[test]
    fn a_broken_worktree_of_a_submodule_is_reported() {
        let fx = Fixture::new(&[]);
        let store = fx.root.join("r/.git/modules/sub");
        std::fs::create_dir_all(store.join("objects")).unwrap();
        std::fs::write(store.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fx.file("wt/a", 1);
        let line = format!("gitdir: {}/worktrees/x\n", store.display());
        std::fs::write(fx.root.join("wt/.git"), line).unwrap();
        assert_eq!(task(1, vec![]).notices(&fx.ctx()).len(), 1);
    }

    /// A submodule of a bare repo that has no `.git` in its name.
    #[test]
    fn a_submodule_of_a_plainly_named_bare_repo_is_not_a_broken_worktree() {
        let fx = Fixture::new(&[]);
        let bare = fx.root.join("mirror");
        std::fs::create_dir(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare"]);
        for name in ["worktrees/lib", "a/worktrees/lib"] {
            fx.file("sub/a", 1);
            let line = format!("gitdir: {}/modules/{name}\n", bare.display());
            std::fs::write(fx.root.join("sub/.git"), line).unwrap();
            assert_eq!(task(1, vec![]).notices(&fx.ctx()), vec![], "{name}");
        }
    }

    #[test]
    fn a_bare_repo_called_modules_can_have_a_broken_worktree() {
        let fx = Fixture::new(&[]);
        let bare = fx.root.join("modules");
        std::fs::create_dir(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare"]);
        fx.file("wt/a", 1);
        let line = format!("gitdir: {}/worktrees/x\n", bare.display());
        std::fs::write(fx.root.join("wt/.git"), line).unwrap();
        assert_eq!(task(1, vec![]).notices(&fx.ctx()).len(), 1);
    }

    /// The drive may simply be unplugged, so nothing is broken.
    #[test]
    fn a_worktree_of_a_repo_on_an_unmounted_drive_is_not_reported() {
        let fx = Fixture::new(&[]);
        fx.file("wt/a", 1);
        let gone = "gitdir: /Volumes/picard-no-such-drive/r/.git/worktrees/x\n";
        std::fs::write(fx.root.join("wt/.git"), gone).unwrap();
        assert_eq!(task(1, vec![]).notices(&fx.ctx()), vec![]);
    }

    #[test]
    fn only_a_path_under_a_missing_volume_counts_as_unmounted() {
        assert!(on_unmounted_volume(Path::new(
            "/Volumes/picard-no-such-drive/r"
        )));
        assert!(on_unmounted_volume(Path::new(
            "/Volumes/picard-no-such-drive"
        )));
        assert!(!on_unmounted_volume(Path::new("/gone/r/.git/worktrees/x")));
        assert!(!on_unmounted_volume(Path::new("Volumes/gone/r")));
        assert!(!on_unmounted_volume(Path::new("/Volumes")));
    }

    #[test]
    fn a_relative_git_file_is_read_from_its_own_folder() {
        let fx = Fixture::new(&[]);
        fx.file("wt/a", 1);
        std::fs::write(fx.root.join("wt/.git"), "gitdir: ../r/.git/worktrees/wt\n").unwrap();
        assert_eq!(task(1, vec![]).notices(&fx.ctx()).len(), 1);
    }

    #[test]
    fn healthy_checkouts_and_submodules_are_not_broken_worktrees() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        worktree(&r, "fine");
        // A submodule whose name makes its `.git` file look like a worktree's.
        for line in [
            "gitdir: ../.git/modules/worktrees/lib\n",
            "gitdir: /gone/s.git/modules/worktrees/lib\n",
        ] {
            fx.file("repo/sub/a", 1);
            std::fs::write(fx.root.join("repo/sub/.git"), line).unwrap();
            assert_eq!(task(1, vec![]).notices(&fx.ctx()), vec![], "{line}");
        }
    }

    #[test]
    fn a_repo_in_a_folder_called_modules_can_have_a_broken_worktree() {
        let wt = Path::new("/w");
        assert_eq!(
            worktree_record(wt, b"gitdir: /x/modules/r/.git/worktrees/a\n"),
            Some(PathBuf::from("/x/modules/r/.git/worktrees/a"))
        );
    }

    #[test]
    fn reads_only_the_exact_form_of_a_worktree_git_file() {
        let wt = Path::new("/w");
        for bad in [
            &b""[..],
            b"gitdir: /r/.git/worktrees/a",
            b"gitdir: /r/.git/worktrees/\n",
            b"gitdir: /r/.git/worktrees/..\n",
            b"gitdir: /r/.git/worktrees/a/b\n",
            b"gitdir: /r/.git\n",
            b"gitdir: \n",
            b"gitdir: /r/.git/worktrees/a\nmore\n",
            b"gitdir:/r/.git/worktrees/a\n",
            b"nonsense /r/.git/worktrees/a\n",
            b"gitdir: /r/\xff/worktrees/a\n",
        ] {
            assert_eq!(worktree_record(wt, bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_symlinked_git_file_is_not_followed() {
        let fx = Fixture::new(&[]);
        fx.file("wt/a", 1);
        let bait = fx.file("bait", 1);
        std::fs::write(&bait, "gitdir: /gone/.git/worktrees/a\n").unwrap();
        std::os::unix::fs::symlink(&bait, fx.root.join("wt/.git")).unwrap();
        assert_eq!(task(1, vec![]).notices(&fx.ctx()), vec![]);
    }

    #[test]
    fn a_git_file_past_the_limit_is_not_read() {
        let fx = Fixture::new(&[]);
        fx.file("wt/a", 1);
        let long = format!("gitdir: /gone/.git/worktrees/{}\n", "a".repeat(20_000));
        std::fs::write(fx.root.join("wt/.git"), long).unwrap();
        assert_eq!(task(1, vec![]).notices(&fx.ctx()), vec![]);
    }

    #[test]
    fn the_search_for_broken_worktrees_keeps_the_walk_limits() {
        let fx = Fixture::new(&["**/private/**"]);
        let gone = "gitdir: /gone/.git/worktrees/a\n";
        let deep = format!("{}wt/.git", "d/".repeat(SEARCH_DEPTH));
        for path in [
            "node_modules/x/.git",
            "target/.git",
            "private/x/.git",
            &deep,
        ] {
            fx.file(path, 1);
            std::fs::write(fx.root.join(path), gone).unwrap();
        }
        assert_eq!(task(1, vec![]).notices(&fx.ctx()), vec![]);
    }

    /// A repo at `lib` with one commit, as fetched from a network remote.
    fn make_clone(lib: &Path) {
        std::fs::create_dir_all(lib).unwrap();
        git(lib, &["init", "-q"]);
        commit(lib, "A.php");
        git(
            lib,
            &["remote", "add", "origin", "https://example.invalid/a"],
        );
        git(lib, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    }

    #[test]
    fn a_worktree_with_a_hidden_edit_is_kept() {
        for flag in ["--skip-worktree", "--assume-unchanged"] {
            let fx = Fixture::new(&[]);
            let r = repo(&fx);
            let wt = worktree(&r, "hidden");
            git(&wt, &["update-index", flag, "README"]);
            std::fs::write(wt.join("README"), "edited").unwrap();
            age(&fx, &wt, 1);
            assert_eq!(
                git(&wt, &["status", "--porcelain"]),
                "",
                "status must not see it, or this test proves nothing"
            );
            assert!(
                task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty(),
                "{flag}"
            );
        }
    }

    #[test]
    fn a_hidden_edit_made_after_the_scan_is_refused() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "hidden");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["hidden"]);
        git(&wt, &["update-index", "--skip-worktree", "README"]);
        let report = t.run(&ctx, &found);
        assert!(
            report.failed[0].1.contains("could hide an edit"),
            "{report:?}"
        );
        assert!(wt.exists());
    }

    /// Hiding a file after every other check must still stop the `--force`.
    #[test]
    fn a_hidden_edit_stops_a_forced_removal_at_the_last_moment() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = partly_deleted(&fx, &r, "half");
        let armed = fx.dir.path().join("armed");
        let hide = format!(
            "git -C '{}' update-index --skip-worktree README",
            wt.display()
        );
        let used = InUse::from_cwds(vec![]);
        let t = GitWorktrees::new(
            git_with_hook(fx.dir.path(), "status", 2, &armed, &hide),
            days(14),
            Duration::from_secs(30 * 60),
            Arc::new(move || Ok(used.clone())),
        );
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["half"]);
        std::fs::write(&armed, "").unwrap();
        let report = t.run(&ctx, &found);
        assert!(
            report.failed[0].1.contains("could hide an edit"),
            "{report:?}"
        );
        assert!(wt.exists());
    }

    /// `written_since` skips `.git`, so a commit in the clone after the last
    /// check of it would otherwise go unseen. `worktree list` runs in the
    /// re-judging, after `unsafe_to_inspect` has passed the clone.
    #[test]
    fn a_commit_in_a_vendor_clone_after_its_check_is_refused() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let (wt, lib) = vendored_worktree(&r);
        age(&fx, &wt, 1);
        let armed = fx.dir.path().join("armed");
        let write = format!("echo commit > '{}/.git/new-ref'", lib.display());
        let used = InUse::from_cwds(vec![]);
        let t = GitWorktrees::new(
            git_with_hook(fx.dir.path(), "worktree", 1, &armed, &write),
            days(14),
            Duration::from_secs(30 * 60),
            Arc::new(move || Ok(used.clone())),
        );
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["packages"]);
        std::fs::write(&armed, "").unwrap();
        let report = t.run(&ctx, &found);
        assert_eq!(
            report.failed[0].1, "changed since the run started",
            "{report:?}"
        );
        assert!(wt.exists());
    }

    /// A clone at `wt/vendor/acme/lib`, in a worktree that ignores `vendor/`,
    /// with its one commit on a remote branch.
    fn vendored_worktree(r: &Path) -> (PathBuf, PathBuf) {
        std::fs::write(r.join(".gitignore"), "vendor/\n").unwrap();
        git(r, &["add", "."]);
        git(r, &["commit", "-qm", "ignore vendor"]);
        let wt = worktree(r, "packages");
        let lib = wt.join("vendor/acme/lib");
        make_clone(&lib);
        (wt, lib)
    }

    #[test]
    fn a_worktree_with_a_clean_pushed_vendor_clone_is_removed() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let (wt, _) = vendored_worktree(&r);
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["packages"]);
        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");
        assert!(!wt.exists());
    }

    #[test]
    fn a_worktree_with_a_vendor_clone_holding_local_work_is_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let (wt, lib) = vendored_worktree(&r);
        commit(&lib, "fix.php");
        age(&fx, &wt, 1);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    /// `remove_one` runs the same check, so work added after the scan keeps it.
    #[test]
    fn a_vendor_clone_that_gains_work_after_the_scan_keeps_its_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let (wt, lib) = vendored_worktree(&r);
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["packages"]);
        commit(&lib, "fix.php");
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert!(report.failed[0].1.contains("holds another git checkout"));
        assert!(lib.join("fix.php").exists());
    }

    #[test]
    fn a_clone_in_an_agent_worktree_inside_a_worktree_stays_refused() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        std::fs::write(r.join(".gitignore"), ".claude/\nvendor/\n").unwrap();
        git(&r, &["add", "."]);
        git(&r, &["commit", "-qm", "ignore"]);
        let wt = worktree(&r, "outer");
        let lib = wt.join(".claude/worktrees/inner/vendor/lib");
        make_clone(&lib);
        age(&fx, &wt, 1);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    /// A worktree found clean must never earn `--force` from a later deletion.
    #[test]
    fn a_clean_candidate_that_loses_a_file_is_refused() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        commit(&r, "other");
        let wt = worktree(&r, "clean");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["clean"]);
        std::fs::remove_file(wt.join("other")).unwrap();
        let report = t.run(&ctx, &found);
        assert_eq!(report.failed[0].1, "now has uncommitted changes");
        assert!(wt.exists());
    }

    #[test]
    fn a_partly_deleted_worktree_that_lost_its_git_file_is_refused() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = partly_deleted(&fx, &r, "half");
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["half"]);
        std::fs::remove_file(wt.join(".git")).unwrap();
        let report = t.run(&ctx, &found);
        assert_eq!(report.failed[0].1, "no longer has its .git file");
        assert!(wt.exists());
    }

    #[test]
    fn reads_only_deleted_files_as_deletions_only() {
        assert!(deletions_only(" D a\n D \"b c\"\n"));
        for other in [
            "",
            "\n",
            " D a\n M b\n",
            " D a\n?? b\n",
            "D  a\n",
            "DD a\n",
            "AD a\n",
            " Da\n",
            "## main\n D a\n",
            " D a\n\n",
        ] {
            assert!(!deletions_only(other), "{other:?}");
        }
    }

    #[test]
    fn lists_untracked_files_under_agent_names() {
        let names: Vec<String> = [".claude", ".mcp.json", "CLAUDE.md"]
            .iter()
            .map(|n| n.to_string())
            .collect();
        assert_eq!(
            untracked_agent_paths(
                "?? .claude/rules/a.md\n?? .mcp.json\n?? CLAUDE.md\n",
                &names
            ),
            Some(vec![".claude/rules/a.md", ".mcp.json", "CLAUDE.md"])
        );
        for other in [
            "",
            "\n",
            " M CLAUDE.md\n",
            "A  CLAUDE.md\n",
            "?? .claude/rules/a.md\n?? notes.txt\n",
            "?? .claude/worktrees/nested/\n",
            "?? \".claude/a\\nb\"\n",
            "?? .claudex/a\n",
            "?? src/.claude/a\n",
            "?? .mcp.json\n\n",
        ] {
            assert_eq!(untracked_agent_paths(other, &names), None, "{other:?}");
        }
    }

    #[test]
    fn same_entry_compares_bytes_and_symlink_targets() {
        let d = tempfile::tempdir().unwrap();
        let (wa, wb) = (d.path().join("wa"), d.path().join("wb"));
        std::fs::create_dir_all(&wa).unwrap();
        std::fs::create_dir_all(&wb).unwrap();
        let both = |rel: &str, a: &dyn Fn(&Path), b: &dyn Fn(&Path)| {
            a(&wa.join(rel));
            b(&wb.join(rel));
            same_entry(&wa, &wb, Path::new(rel))
        };
        let write = |text: &'static str| move |p: &Path| std::fs::write(p, text).unwrap();
        let link = |to: PathBuf| move |p: &Path| std::os::unix::fs::symlink(&to, p).unwrap();
        let dir = |p: &Path| std::fs::create_dir(p).unwrap();
        let none = |_: &Path| {};
        assert!(both("same", &write("x"), &write("x")));
        assert!(!both("bytes", &write("x"), &write("y")));
        assert!(!both("missing", &write("x"), &none));
        assert!(!both("dir", &dir, &dir));
        assert!(both("l1", &link("/s".into()), &link("/s".into())));
        assert!(!both("l2", &link("/s".into()), &link("/t".into())));
        assert!(both(
            "own",
            &link(wa.join(".agents/x")),
            &link(wb.join(".agents/x"))
        ));
        assert!(!both(
            "cross",
            &link(wa.join(".agents/x")),
            &link(wb.join(".agents/y"))
        ));
        std::fs::write(wa.join("target"), "x").unwrap();
        assert!(
            !both("followed", &link(wa.join("target")), &write("x")),
            "symlinks are not followed"
        );
    }

    /// Writes the config Automatic puts into every checkout, none of which
    /// the repo ignores, into `dir`.
    fn add_agent_config(dir: &Path) {
        for sub in [".agents/skills", ".claude/rules", ".codex", ".cursor"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        for file in [
            ".claude/rules/r.md",
            ".codex/config.toml",
            ".cursor/mcp.json",
            ".mcp.json",
            "CLAUDE.md",
        ] {
            std::fs::write(dir.join(file), "generated").unwrap();
        }
        std::os::unix::fs::symlink("/opt/skills/a", dir.join(".agents/skills/a")).unwrap();
        // Automatic links each skill to its own checkout's copy, by absolute
        // path. Not canonical, as Automatic writes the path it was given.
        std::fs::create_dir_all(dir.join(".claude/skills")).unwrap();
        std::os::unix::fs::symlink(dir.join(".agents/skills/a"), dir.join(".claude/skills/a"))
            .unwrap();
    }

    /// A done worktree, aged 2 days, holding the same agent config as the
    /// main checkout `r`.
    fn done_with_agent_config(fx: &Fixture, r: &Path) -> PathBuf {
        let wt = worktree(r, "done");
        git(r, &["branch", "other", "done"]);
        add_agent_config(r);
        add_agent_config(&wt);
        age(fx, &wt, 2);
        wt
    }

    #[test]
    fn a_done_worktree_holding_only_main_agent_config_goes() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = done_with_agent_config(&fx, &r);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["done"]);
        assert!(
            found[0].reason.ends_with(", holds only agent config"),
            "{}",
            found[0].reason
        );
        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");
        assert!(!wt.exists());
    }

    /// Each of these is work, or could hide work, so the worktree stays.
    /// The agent config files are written after the worktree is aged, so a
    /// fresh draft there is kept even though its mtime does not count.
    #[test]
    fn agent_config_without_an_identical_main_copy_keeps_the_worktree() {
        let draft = |wt: &Path| {
            std::fs::create_dir_all(wt.join(".claude/skills/mine")).unwrap();
            std::fs::write(wt.join(".claude/skills/mine/SKILL.md"), "draft").unwrap();
        };
        let edited_copy = |wt: &Path| std::fs::write(wt.join("CLAUDE.md"), "mine").unwrap();
        let other_symlink = |wt: &Path| {
            std::fs::remove_file(wt.join(".agents/skills/a")).unwrap();
            std::os::unix::fs::symlink("/mine", wt.join(".agents/skills/a")).unwrap();
        };
        let bare_repo = |wt: &Path| {
            let stash = wt.join(".claude/stash.git");
            git(wt, &["init", "-q", "--bare", stash.to_str().unwrap()]);
            git(
                wt,
                &[
                    "push",
                    "-q",
                    stash.to_str().unwrap(),
                    "HEAD:refs/heads/precious",
                ],
            );
        };
        let other_file = |wt: &Path| std::fs::write(wt.join("notes.txt"), "mine").unwrap();
        let edited_tracked = |wt: &Path| std::fs::write(wt.join("README"), "edited").unwrap();
        for change in [
            &draft as &dyn Fn(&Path),
            &edited_copy,
            &other_symlink,
            &bare_repo,
            &other_file,
            &edited_tracked,
        ] {
            let fx = Fixture::new(&[]);
            let r = repo(&fx);
            let wt = done_with_agent_config(&fx, &r);
            change(&wt);
            let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
            assert!(found.is_empty(), "{found:?}");
        }
    }

    /// The agent config rule only relaxes the status check. Commits that no
    /// other branch holds still keep the worktree.
    #[test]
    fn agent_config_does_not_excuse_unheld_commits() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "work");
        commit(&wt, "mine");
        add_agent_config(&r);
        add_agent_config(&wt);
        age(&fx, &wt, 2);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    #[test]
    fn a_change_between_scan_and_removal_keeps_an_agent_config_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = done_with_agent_config(&fx, &r);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["done"]);
        std::fs::write(wt.join(".claude/rules/r.md"), "mine").unwrap();
        age(&fx, &wt, 2);
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(report.failed[0].1, "now has uncommitted changes");
        assert!(wt.exists());
    }

    /// An edit made after every other check must still stop the `--force`.
    #[test]
    fn the_last_status_before_forcing_out_agent_config_stops_it() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = done_with_agent_config(&fx, &r);
        let armed = fx.dir.path().join("armed");
        let edit = format!("echo mine > '{}'", wt.join("notes.txt").display());
        let used = InUse::from_cwds(vec![]);
        let t = GitWorktrees::new(
            git_with_hook(fx.dir.path(), "status", 2, &armed, &edit),
            days(14),
            Duration::from_secs(30 * 60),
            Arc::new(move || Ok(used.clone())),
        );
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["done"]);
        std::fs::write(&armed, "").unwrap();
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(report.failed[0].1, "now has uncommitted changes");
        assert!(wt.join("notes.txt").exists());
    }

    /// A user's `activity_ignore` list replaces the defaults here too.
    #[test]
    fn agent_config_names_come_from_activity_ignore() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        done_with_agent_config(&fx, &r);
        let mut ctx = fx.ctx();
        ctx.not_activity = vec![".claude".to_string()];
        assert!(task(14, vec![]).scan(&ctx).unwrap().is_empty());
    }

    #[test]
    fn fresh_merged_worktree_waits_for_min_idle() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        worktree(&r, "brand-new");
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    #[test]
    fn worktree_in_use_is_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "busy");
        age(&fx, &wt, 1);
        let inside = wt.canonicalize().unwrap().join("src");
        assert!(task(14, vec![inside]).scan(&fx.ctx()).unwrap().is_empty());
    }

    #[test]
    fn dirty_and_untracked_worktrees_are_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let dirty = worktree(&r, "dirty");
        std::fs::write(dirty.join("README"), "changed").unwrap();
        let untracked = worktree(&r, "untracked");
        std::fs::write(untracked.join("notes.txt"), "mine").unwrap();
        age(&fx, &dirty, 30);
        age(&fx, &untracked, 30);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    /// A stale untracked cache, set in worktree config, lists a folder that is
    /// now empty. `worktree remove` reads that cache and would refuse, although
    /// Picard's own status check finds the worktree clean.
    #[test]
    fn stale_untracked_cache_does_not_block_removal() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        git(&r, &["config", "extensions.worktreeConfig", "true"]);
        let wt = worktree(&r, "stale-cache");
        git(
            &wt,
            &["config", "--worktree", "core.untrackedCache", "true"],
        );
        // Not `.claude`, which a global excludes file may ignore.
        let folder = wt.join("notes");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("settings.json"), "{}").unwrap();
        age(&fx, &wt, 1);
        // The cache records which exclude files built it, and git rebuilds it
        // when they differ. So it is built with the same global config that
        // Picard's git reads, not the fixture's isolated config.
        let status = || {
            let out = Command::new("git")
                .arg("-C")
                .arg(&wt)
                .args(["status", "--porcelain", "--untracked-files=normal"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        // Records `notes/` and its mtime in the index's untracked cache.
        status();
        // Emptying the folder and putting its mtime back leaves the cache stale.
        let mtime = filetime::FileTime::from_last_modification_time(&folder.metadata().unwrap());
        std::fs::remove_file(folder.join("settings.json")).unwrap();
        filetime::set_file_mtime(&folder, mtime).unwrap();
        assert_eq!(status(), "?? notes/\n");

        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["stale-cache"]);
        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");
        assert!(!wt.exists());
    }

    #[test]
    fn locked_worktree_is_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "locked");
        git(&r, &["worktree", "lock", wt.to_str().unwrap()]);
        age(&fx, &wt, 30);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    #[test]
    fn unmerged_branch_without_upstream_is_kept_even_when_stale() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "local-only");
        commit(&wt, "wip");
        age(&fx, &wt, 60);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
    }

    #[test]
    fn pushed_unmerged_branch_is_removed_once_stale() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let remote = fx.dir.path().join("remote.git");
        git(
            fx.dir.path(),
            &["init", "-q", "--bare", remote.to_str().unwrap()],
        );
        git(&r, &["remote", "add", "origin", remote.to_str().unwrap()]);
        let wt = worktree(&r, "pushed");
        commit(&wt, "work");
        git(&wt, &["push", "-q", "-u", "origin", "pushed"]);

        age(&fx, &wt, 5);
        assert!(
            task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty(),
            "not stale yet"
        );
        age(&fx, &wt, 20);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["pushed"]);
        assert_eq!(found[0].reason, "idle 20 days");
        assert_near(
            found[0].eligible_at.unwrap(),
            SystemTime::now() - days(20) + days(14),
        );
    }

    #[test]
    fn a_done_worktree_is_eligible_once_idle_for_min_idle() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "done");
        git(&r, &["branch", "other", "done"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["done"]);
        let min_idle = Duration::from_secs(30 * 60);
        assert_near(
            found[0].eligible_at.unwrap(),
            SystemTime::now() - days(1) + min_idle,
        );
    }

    #[test]
    fn detached_head_only_when_held_by_a_local_branch() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let on_main = r.join(".claude/worktrees/agent-on-main");
        git(
            &r,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                on_main.to_str().unwrap(),
            ],
        );
        let off_main = r.join(".claude/worktrees/agent-off-main");
        git(
            &r,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                off_main.to_str().unwrap(),
            ],
        );
        commit(&off_main, "orphan-work");
        age(&fx, &on_main, 1);
        age(&fx, &off_main, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["agent-on-main"]);
    }

    /// Checks out a new `dev` branch in the main worktree, as a repo that
    /// integrates somewhere other than its default branch does.
    fn integrate_on_dev(repo: &Path) {
        git(repo, &["checkout", "-q", "-b", "dev"]);
    }

    fn reason_of<'a>(found: &'a [Candidate], name: &str) -> &'a str {
        &found
            .iter()
            .find(|c| c.path.file_name().is_some_and(|n| n == name))
            .unwrap_or_else(|| panic!("{name} is not a candidate: {found:?}"))
            .reason
    }

    #[test]
    fn merge_commit_into_another_branch_counts_as_merged() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        integrate_on_dev(&r);
        let wt = worktree(&r, "feat");
        commit(&wt, "feature");
        git(&r, &["merge", "-q", "--no-ff", "-m", "merge feat", "feat"]);
        // Cut after the merge, so it holds the merge commit too. It sorts
        // before "dev", so only the main checkout coming first names dev.
        git(&r, &["branch", "aaa-later"]);
        age(&fx, &wt, 1);

        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["feat"]);
        let reason = reason_of(&found, "feat");
        assert!(reason.starts_with("merged into dev by "), "{reason}");
        assert!(reason.ends_with(", idle 24 h"), "{reason}");

        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");
        assert!(git(&r, &["branch", "--list", "feat"]).contains("feat"));
    }

    #[test]
    fn fast_forward_into_another_branch_counts_as_merged_from_the_reflog() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        integrate_on_dev(&r);
        let wt = worktree(&r, "ff");
        commit(&wt, "feature");
        git(&r, &["merge", "-q", "--ff-only", "ff"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["ff"]);
        assert_eq!(
            reason_of(&found, "ff"),
            "merged into dev (reflog), idle 24 h"
        );
    }

    #[test]
    fn detached_head_at_a_merge_result_counts_as_merged_from_the_reflog() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        integrate_on_dev(&r);
        let feat = worktree(&r, "feat");
        commit(&feat, "feature");
        git(&r, &["merge", "-q", "--no-ff", "-m", "merge feat", "feat"]);
        let at_merge = r.join(".claude/worktrees/at-merge");
        git(
            &r,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                at_merge.to_str().unwrap(),
                "dev",
            ],
        );
        age(&fx, &at_merge, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(
            reason_of(&found, "at-merge"),
            "merged into dev (reflog), idle 24 h"
        );
    }

    /// A branch stacked on top holds the commits, though nothing merged them.
    /// Removing the worktree loses no commit, so it is done.
    #[test]
    fn branch_held_by_another_branch_without_a_merge_counts_as_done() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "base");
        commit(&wt, "work");
        git(&r, &["branch", "stacked", "base"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["base"]);
        assert_eq!(reason_of(&found, "base"), "on stacked, idle 24 h");
    }

    /// A detached worktree whose commit is held by a branch made for it, as
    /// Claude Code does. The branch keeps the commit, so the worktree is done.
    #[test]
    fn detached_head_held_by_a_branch_made_for_it_counts_as_done() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = r.join(".claude/worktrees/agent-own");
        git(
            &r,
            &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()],
        );
        commit(&wt, "agent-work");
        let head = git(&wt, &["rev-parse", "HEAD"]);
        git(&r, &["branch", "agent-own-branch", head.trim()]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(
            reason_of(&found, "agent-own"),
            "on agent-own-branch, idle 24 h"
        );
    }

    /// When a branch merges something else in, the branch's own commit is
    /// the merge's first parent. That is not evidence it was merged anywhere,
    /// so the reason names the branch without claiming a merge.
    #[test]
    fn first_parent_of_a_merge_is_named_by_its_branch_not_as_merged() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "base");
        commit(&wt, "work");
        git(&r, &["branch", "other", "main"]);
        git(&r, &["checkout", "-q", "other"]);
        commit(&r, "other-work");
        git(&r, &["checkout", "-q", "-b", "combo", "base"]);
        git(
            &r,
            &["merge", "-q", "--no-ff", "-m", "merge other", "other"],
        );
        git(&r, &["checkout", "-q", "main"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["base"]);
        assert_eq!(reason_of(&found, "base"), "on combo, idle 24 h");
    }

    #[test]
    fn every_branch_in_an_octopus_merge_counts_as_merged() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        integrate_on_dev(&r);
        let a = worktree(&r, "octo-a");
        commit(&a, "a.txt");
        let b = worktree(&r, "octo-b");
        commit(&b, "b.txt");
        git(
            &r,
            &[
                "merge", "-q", "--no-ff", "-m", "octopus", "octo-a", "octo-b",
            ],
        );
        age(&fx, &a, 1);
        age(&fx, &b, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        for name in ["octo-a", "octo-b"] {
            let reason = reason_of(&found, name);
            assert!(reason.starts_with("merged into dev by "), "{reason}");
        }
    }

    /// Without its reflog, a fast-forward leaves no record. The commits are
    /// still in another branch, so the worktree is done, and the reason names
    /// that branch.
    #[test]
    fn fast_forward_with_an_expired_reflog_is_named_by_its_branch() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        integrate_on_dev(&r);
        let wt = worktree(&r, "ff-old");
        commit(&wt, "feature");
        git(&r, &["merge", "-q", "--ff-only", "ff-old"]);
        git(&r, &["reflog", "expire", "--expire=now", "--all"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(reason_of(&found, "ff-old"), "on dev, idle 24 h");
    }

    /// Git cannot tell which way a merge went. Merging a branch into another
    /// to sync it, here an integration branch into a feature branch, counts
    /// as merged. The README and module doc say so. The branch is kept.
    #[test]
    fn a_branch_merged_in_to_sync_another_counts_as_merged() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let dev = worktree(&r, "dev");
        commit(&dev, "integration-work");
        git(&r, &["checkout", "-q", "-b", "feature"]);
        commit(&r, "feature-work");
        git(&r, &["merge", "-q", "--no-ff", "-m", "sync dev", "dev"]);
        age(&fx, &dev, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        let reason = reason_of(&found, "dev");
        assert!(reason.starts_with("merged into feature by "), "{reason}");
    }

    fn head_of(dir: &Path) -> String {
        git(dir, &["rev-parse", "HEAD"]).trim().to_string()
    }

    /// Adds a worktree at `repo/.claude/worktrees/<name>` with a detached HEAD.
    fn detached(repo: &Path, name: &str) -> PathBuf {
        let p = repo.join(".claude/worktrees").join(name);
        git(
            repo,
            &["worktree", "add", "-q", "--detach", p.to_str().unwrap()],
        );
        p
    }

    /// Cherry-picks `ids` onto `branch` in the main worktree, then checks out
    /// `main` again. A commit of the branch's own goes first, so each copy
    /// gets a new parent and a new id, even within the same second. It adds
    /// only its own file: `git add .` would add the linked worktrees under
    /// `.claude/worktrees` as embedded repositories.
    fn pick_onto(repo: &Path, branch: &str, ids: &[&str]) {
        git(repo, &["checkout", "-q", branch]);
        commit_only(repo, &format!("{branch}-work"));
        for id in ids {
            git(repo, &["cherry-pick", id]);
        }
        git(repo, &["checkout", "-q", "main"]);
    }

    /// Commits a new `file` alone. In the main worktree, `git add .` would add
    /// the linked worktrees under `.claude/worktrees` as embedded repositories.
    fn commit_only(dir: &Path, file: &str) {
        std::fs::write(dir.join(file), file).unwrap();
        git(dir, &["add", "--", file]);
        git(dir, &["commit", "-qm", file]);
    }

    /// Adds a bare `origin` outside the roots to `repo`.
    fn add_origin(fx: &Fixture, repo: &Path) {
        let remote = fx.dir.path().join("remote.git");
        git(
            fx.dir.path(),
            &["init", "-q", "--bare", remote.to_str().unwrap()],
        );
        git(repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
    }

    /// True if any local branch holds `id`.
    fn on_a_branch(repo: &Path, id: &str) -> bool {
        !git(repo, &["branch", "--contains", id]).trim().is_empty()
    }

    #[test]
    fn detached_commit_cherry_picked_to_main_counts_as_done() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "agent-picked");
        commit(&wt, "agent-work");
        let id = head_of(&wt);
        pick_onto(&r, "main", &[&id]);
        assert!(!on_a_branch(&r, &id), "only a copy may be on main");
        age(&fx, &wt, 1);

        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["agent-picked"]);
        assert_eq!(
            reason_of(&found, "agent-picked"),
            "cherry-picked to another branch, idle 24 h"
        );
        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");
        assert!(!wt.exists());
    }

    #[test]
    fn unpushed_branch_whose_commits_were_all_cherry_picked_counts_as_done() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "picked");
        commit(&wt, "one");
        let one = head_of(&wt);
        commit(&wt, "two");
        let two = head_of(&wt);
        pick_onto(&r, "main", &[&one, &two]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["picked"]);
        assert_eq!(
            reason_of(&found, "picked"),
            "cherry-picked to another branch, idle 24 h"
        );
    }

    #[test]
    fn picks_spread_over_two_branches_count_as_done() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "spread");
        commit(&wt, "one");
        let one = head_of(&wt);
        commit(&wt, "two");
        let two = head_of(&wt);
        git(&r, &["branch", "left", "main"]);
        git(&r, &["branch", "right", "main"]);
        pick_onto(&r, "left", &[&one]);
        pick_onto(&r, "right", &[&two]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(
            reason_of(&found, "spread"),
            "cherry-picked to another branch, idle 24 h"
        );
    }

    #[test]
    fn worktree_with_only_some_commits_cherry_picked_is_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "half");
        commit(&wt, "one");
        let one = head_of(&wt);
        commit(&wt, "two");
        pick_onto(&r, "main", &[&one]);
        age(&fx, &wt, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    /// Patch ids skip merges, so a merge could hold work, such as a conflict
    /// resolution, that no copy has.
    #[test]
    fn merge_among_the_commits_blocks_a_cherry_pick_match() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "mixed");
        commit(&wt, "one");
        let one = head_of(&wt);
        git(&wt, &["checkout", "-q", "--detach"]);
        commit(&wt, "side");
        let side = head_of(&wt);
        git(&wt, &["checkout", "-q", "mixed"]);
        git(&wt, &["merge", "-q", "--no-ff", "-m", "merge side", &side]);
        // Every commit but the merge has a copy on main.
        pick_onto(&r, "main", &[&one, &side]);
        age(&fx, &wt, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    /// Patch ids come from git's own diff, so the cherry-pick check runs no
    /// external diff or textconv program that the repo config names.
    #[test]
    fn cherry_pick_check_runs_no_repo_diff_program() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let marker = fx.dir.path().join("diff-program-ran");
        let script = tripwire(fx.dir.path(), &marker);
        let script = script.to_str().unwrap();
        std::fs::write(r.join(".gitattributes"), "* diff=evil\n").unwrap();
        git(&r, &["add", ".gitattributes"]);
        git(&r, &["commit", "-qm", "attrs"]);
        let wt = detached(&r, "diffed");
        commit(&wt, "agent-work");
        let id = head_of(&wt);
        pick_onto(&r, "main", &[&id]);
        for key in ["diff.external", "diff.evil.command", "diff.evil.textconv"] {
            git(&r, &["config", key, script]);
        }
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(
            !marker.exists(),
            "repo-configured diff program was executed"
        );
        assert_eq!(
            reason_of(&found, "diffed"),
            "cherry-picked to another branch, idle 24 h"
        );
    }

    #[test]
    fn head_on_a_branch_checked_out_in_another_worktree_counts_as_done() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let first = worktree(&r, "first");
        commit(&first, "work");
        let second = r.join(".claude/worktrees/second");
        git(
            &r,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "second",
                second.to_str().unwrap(),
                "first",
            ],
        );
        age(&fx, &first, 1);
        // The second worktree is fresh, so only the first is a candidate.
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["first"]);
        assert_eq!(reason_of(&found, "first"), "on second, idle 24 h");
    }

    #[test]
    fn repo_without_main_or_master_is_still_checked() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        git(&r, &["branch", "-m", "main", "trunk"]);
        assert_eq!(
            git(&r, &["for-each-ref", "--format=%(refname)", "refs/heads/"]),
            "refs/heads/trunk\n"
        );
        let held = worktree(&r, "held");
        let orphan = detached(&r, "orphan");
        commit(&orphan, "orphan-work");
        age(&fx, &held, 1);
        age(&fx, &orphan, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["held"]);
        assert_eq!(reason_of(&found, "held"), "on trunk, idle 24 h");
    }

    #[test]
    fn reads_commits_and_merges_from_rev_list_parents() {
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|x| x.repeat(40));
        let linear = format!("{a} {b}\n{b} {c}\n{c}\n");
        assert_eq!(
            non_merge_commits(&linear),
            Ok(vec![a.as_str(), b.as_str(), c.as_str()])
        );
        let with_merge = format!("{a} {b}\n{b} {c} {d}\n");
        assert_eq!(non_merge_commits(&with_merge), Err(b.as_str()));
        assert_eq!(non_merge_commits(""), Ok(vec![]));
    }

    #[test]
    fn reads_patch_equivalent_commits_from_cherry_mark() {
        let [a, b, c] = ["a", "b", "c"].map(|x| x.repeat(40));
        // A `commit` header, as `--format` would add, is not a mark.
        let raw = format!("={a}\n+{b}\ncommit ={c}\n");
        assert_eq!(patch_equivalent(&raw), HashSet::from([a.as_str()]));
    }

    #[test]
    fn finds_commits_that_make_the_same_change() {
        let [a, b, c, p, q] = ["a", "b", "c", "p", "q"].map(|x| x.repeat(40));
        let ids = [a.as_str(), b.as_str(), c.as_str()];
        let distinct = format!("{p} {a}\n{q} {b}\n");
        assert_eq!(repeated_patch(&ids, &distinct), None, "one empty commit");
        let same = format!("{p} {a}\n{p} {c}\n");
        let why = repeated_patch(&ids, &same).unwrap();
        assert!(why.contains("make the same change"), "{why}");
        let two_empty = format!("{p} {a}\n");
        let why = repeated_patch(&ids, &two_empty).unwrap();
        assert!(why.contains("both change nothing"), "{why}");
        // Output it does not expect can only fail the match.
        assert!(repeated_patch(&ids, "garbage\n").is_some());
        assert!(repeated_patch(&ids, &format!("{p} {q}\n")).is_some());
    }

    #[test]
    fn leaves_symbolic_refs_out_of_the_branches() {
        let raw = "refs/heads/main\t\nrefs/heads/alias\trefs/heads/main\nrefs/heads/x/y\t\n";
        assert_eq!(
            branch_refs(raw).unwrap(),
            vec!["refs/heads/main", "refs/heads/x/y"]
        );
        assert!(branch_refs("refs/heads/no-tab\n").is_err());
    }

    /// Writes a sequence editor named `name` that applies `sed` to the
    /// `rebase -i` todo list.
    fn todo_editor(dir: &Path, name: &str, sed: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join(name);
        std::fs::write(&script, format!("#!/bin/sh\nsed -i.bak '{sed}' \"$1\"\n")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    /// A sequence editor that turns the first `pick` into `edit`, so
    /// `rebase -i` stops after its first commit with a clean tree.
    fn edit_first(dir: &Path) -> PathBuf {
        todo_editor(dir, "edit-first.sh", "1s/^pick/edit/")
    }

    /// Starts `rebase -i main` in `wt`, paused at its first commit.
    fn pause_rebase(fx: &Fixture, wt: &Path) {
        let editor = format!("sequence.editor={}", edit_first(fx.dir.path()).display());
        git(wt, &["-c", &editor, "rebase", "-i", "main"]);
    }

    /// Stopped onto a moved main, HEAD is a reworded copy of the first commit.
    /// The worktree's own branch, not checked out during the rebase, holds
    /// the original, so the copy would match.
    #[test]
    fn paused_rebase_onto_a_moved_base_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "rebasing");
        commit(&wt, "one");
        commit(&wt, "two");
        commit_only(&r, "main-moves");
        pause_rebase(&fx, &wt);
        git(&wt, &["commit", "--amend", "-qm", "one, reworded"]);
        age(&fx, &wt, 1);
        assert_eq!(
            GitCmd::default().operation_in_progress(&wt).unwrap(),
            Some("a rebase")
        );
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    /// Stopped without moving the base, HEAD is the first commit itself, which
    /// the worktree's own branch holds.
    #[test]
    fn paused_rebase_onto_the_same_base_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "rebasing");
        commit(&wt, "one");
        commit(&wt, "two");
        pause_rebase(&fx, &wt);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn bisect_in_progress_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "bisecting");
        for i in 0..6 {
            commit(&wt, &format!("f{i}"));
        }
        git(&wt, &["bisect", "start", "bisecting", "main"]);
        age(&fx, &wt, 1);
        assert_eq!(
            GitCmd::default().operation_in_progress(&wt).unwrap(),
            Some("a bisect")
        );
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn run_refuses_a_worktree_whose_bisect_started_after_the_scan() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "late-bisect");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["late-bisect"]);
        git(&wt, &["bisect", "start"]);
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(report.failed[0].1, "has a bisect in progress");
        assert!(wt.exists());
    }

    /// `cp -R` copies the repo's record of its worktree, which still points at
    /// the original folder, with the HEAD it had then. New work there must
    /// not be judged by that HEAD.
    #[test]
    fn copied_repo_does_not_judge_the_original_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "agent-real");
        let copy = fx.root.join("repo-copy");
        let copied = Command::new("cp")
            .arg("-R")
            .arg(&r)
            .arg(&copy)
            .status()
            .unwrap();
        assert!(copied.success());
        commit(&wt, "precious");
        assert!(!on_a_branch(&r, &head_of(&wt)));
        age(&fx, &wt, 1);

        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert!(found.is_empty(), "{found:?}");
        let listed = t.worktrees(&copy).unwrap();
        let state = t.repo_state(&copy, &listed).unwrap();
        let why = t.identity_problem(&state, &listed[1]).unwrap().unwrap();
        assert!(why.starts_with("belongs to the repo at "), "{why}");

        // Through its own repo, a stale HEAD is refused too.
        let listed = t.worktrees(&r).unwrap();
        let state = t.repo_state(&r, &listed).unwrap();
        let mut stale = listed[1].clone();
        stale.head = head_of(&r);
        let why = t.identity_problem(&state, &stale).unwrap().unwrap();
        assert!(why.starts_with("HEAD is "), "{why}");

        // Removal judges the worktree again, through the repo it points at.
        let offered = Candidate {
            path: wt.clone(),
            bytes: 0,
            reason: "on main, idle 24 h".to_string(),
            estimate: Estimate::Exact,
            eligible_at: None,
        };
        let report = t.run(&ctx, &[offered]);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(report.failed[0].1, "removing it could now lose commits");
        assert!(wt.exists());
    }

    /// The worktree adds a file, reverts it and adds it again. Another branch
    /// has copies of the add and the revert only, so the file is not there.
    /// Git matches the second add to the first add's copy.
    #[test]
    fn a_change_made_again_after_a_revert_needs_a_copy_of_its_own() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "reapplied");
        commit(&wt, "x");
        let add = head_of(&wt);
        git(&wt, &["revert", "--no-edit", "HEAD"]);
        let revert = head_of(&wt);
        git(&wt, &["revert", "--no-edit", "HEAD"]);
        git(&r, &["branch", "other", "main"]);
        pick_onto(&r, "other", &[&add, &revert]);
        age(&fx, &wt, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    /// A symbolic ref under `refs/heads` can name the worktree's own branch or
    /// its HEAD. Either holds its HEAD only by pointing at it.
    #[test]
    fn symbolic_ref_to_the_worktrees_own_branch_or_head_does_not_count() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let own = worktree(&r, "feat");
        commit(&own, "wip");
        git(
            &r,
            &["symbolic-ref", "refs/heads/feat-alias", "refs/heads/feat"],
        );
        let agent = detached(&r, "agent-sym");
        commit(&agent, "agent-work");
        git(
            &r,
            &[
                "symbolic-ref",
                "refs/heads/mirror",
                "worktrees/agent-sym/HEAD",
            ],
        );
        age(&fx, &own, 60);
        age(&fx, &agent, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    /// A symbolic ref under `refs/heads` that names a remote-tracking branch
    /// counts no more than that branch does, for HEAD or for a copy.
    #[test]
    fn symbolic_ref_to_a_remote_tracking_branch_does_not_count() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        add_origin(&fx, &r);
        // HEAD itself pushed, and aliased.
        let held = detached(&r, "agent-held");
        commit(&held, "held-work");
        git(&held, &["push", "-q", "origin", "HEAD:refs/heads/held"]);
        git(
            &r,
            &[
                "symbolic-ref",
                "refs/heads/held-alias",
                "refs/remotes/origin/held",
            ],
        );
        // A copy pushed from a branch since deleted, and aliased.
        let copied = detached(&r, "agent-copied");
        commit(&copied, "copied-work");
        let id = head_of(&copied);
        git(&r, &["branch", "pick", "main"]);
        pick_onto(&r, "pick", &[&id]);
        git(&r, &["push", "-q", "origin", "pick"]);
        git(&r, &["branch", "-q", "-D", "pick"]);
        git(
            &r,
            &[
                "symbolic-ref",
                "refs/heads/pick-alias",
                "refs/remotes/origin/pick",
            ],
        );
        age(&fx, &held, 60);
        age(&fx, &copied, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn copy_held_only_by_a_remote_tracking_branch_does_not_count() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        add_origin(&fx, &r);
        let wt = detached(&r, "remote-copy");
        commit(&wt, "work");
        let id = head_of(&wt);
        git(&r, &["branch", "pick", "main"]);
        pick_onto(&r, "pick", &[&id]);
        git(&r, &["push", "-q", "origin", "pick"]);
        git(&r, &["branch", "-q", "-D", "pick"]);
        age(&fx, &wt, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    /// A worktree on `feat` with commits one and two, pushed to `origin`.
    fn pushed_two_commits(fx: &Fixture, r: &Path) -> (PathBuf, String, String) {
        add_origin(fx, r);
        let wt = worktree(r, "feat");
        commit(&wt, "one");
        let one = head_of(&wt);
        commit(&wt, "two");
        let two = head_of(&wt);
        git(&wt, &["push", "-q", "-u", "origin", "feat"]);
        (wt, one, two)
    }

    #[test]
    fn pushed_branch_with_only_some_commits_copied_waits_for_stale_after() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let (wt, one, _) = pushed_two_commits(&fx, &r);
        pick_onto(&r, "main", &[&one]);
        age(&fx, &wt, 5);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "not stale yet: {found:?}");
        age(&fx, &wt, 20);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(reason_of(&found, "feat"), "idle 20 days");
    }

    #[test]
    fn pushed_branch_with_every_commit_copied_goes_after_min_idle() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let (wt, one, two) = pushed_two_commits(&fx, &r);
        pick_onto(&r, "main", &[&one, &two]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(
            reason_of(&found, "feat"),
            "cherry-picked to another branch, idle 24 h"
        );
    }

    /// Points `child`'s first parent at `parent` in a commit-graph file, with
    /// topological level `level`, as a forged graph would. Git does not check
    /// the file's checksum when it reads it.
    fn forge_first_parent(graph: &Path, child: &str, parent: &str, level: u64) {
        use std::os::unix::fs::PermissionsExt;
        let mut data = std::fs::read(graph).unwrap();
        assert_eq!(&data[..4], b"CGPH");
        let word = |at: usize| u64::from_be_bytes(data[at..at + 8].try_into().unwrap());
        let chunk = |id: &[u8]| {
            let at = (0..usize::from(data[6]))
                .map(|i| 8 + 12 * i)
                .find(|&at| &data[at..at + 4] == id)
                .unwrap();
            usize::try_from(word(at + 4)).unwrap()
        };
        let (fanout, oids, commits) = (chunk(b"OIDF"), chunk(b"OIDL"), chunk(b"CDAT"));
        let count = u32::from_be_bytes(data[fanout + 1020..fanout + 1024].try_into().unwrap());
        let index = |hex: &str| {
            (0..count)
                .find(|&i| {
                    let at = oids + 20 * usize::try_from(i).unwrap();
                    let id: String = data[at..at + 20]
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    id == hex
                })
                .unwrap()
        };
        let (c, p) = (index(child), index(parent));
        let record = commits + 36 * usize::try_from(c).unwrap();
        let date = word(record + 28) & ((1 << 34) - 1);
        data[record + 20..record + 24].copy_from_slice(&p.to_be_bytes());
        data[record + 28..record + 36].copy_from_slice(&((level << 34) | date).to_be_bytes());
        std::fs::set_permissions(graph, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(graph, data).unwrap();
    }

    /// A forged commit-graph claims main holds a commit that no branch holds.
    /// Git trusts the graph unless told not to.
    #[test]
    fn forged_commit_graph_cannot_make_a_branch_hold_a_commit() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "agent-graph");
        commit(&wt, "unique");
        let x = head_of(&wt);
        commit_only(&r, "m1");
        let m1 = head_of(&r);
        commit_only(&r, "m2");
        let m2 = head_of(&r);
        // A branch puts X in the graph while it is written.
        git(&r, &["branch", "graph-tmp", &x]);
        git(
            &r,
            &[
                "-c",
                "commitGraph.generationVersion=1",
                "commit-graph",
                "write",
                "--reachable",
                "--no-progress",
            ],
        );
        git(&r, &["branch", "-D", "graph-tmp"]);
        // The first commit is level 1 and X level 2, so m1 on X is level 3.
        let graph = r.join(".git/objects/info/commit-graph");
        forge_first_parent(&graph, &m1, &x, 3);
        forge_first_parent(&graph, &m2, &m1, 4);
        assert!(
            git(&r, &["branch", "--contains", &x]).contains("main"),
            "the forged graph must fool git that reads it"
        );
        age(&fx, &wt, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    /// A blobless clone with lazy fetch off cannot diff a commit whose blobs
    /// it never fetched, so the cherry-pick check fails with an error. That
    /// must not stop the pushed check.
    #[test]
    fn cherry_pick_check_error_still_lets_a_pushed_worktree_wait_for_stale_after() {
        let fx = Fixture::new(&[]);
        let r = blobless_clone(&fx);
        let wt = worktree(&r, "feat");
        std::fs::write(wt.join("f"), "line1\nmine\n").unwrap();
        git(&wt, &["commit", "-qam", "mine edits f"]);
        git(
            &wt,
            &[
                "-c",
                "protocol.file.allow=always",
                "push",
                "-q",
                "-u",
                "origin",
                "feat",
            ],
        );
        age(&fx, &wt, 20);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(reason_of(&found, "feat"), "idle 20 days");
    }

    /// A blobless clone at `root/repo` of a source outside the roots. Its
    /// local branch `other` edits `f`, and that blob was never fetched, so
    /// git with lazy fetch off cannot diff that commit.
    fn blobless_clone(fx: &Fixture) -> PathBuf {
        let src = fx.dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        git(&src, &["init", "-q"]);
        git(&src, &["config", "uploadpack.allowFilter", "true"]);
        git(&src, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
        std::fs::write(src.join("f"), "line1\nline2\n").unwrap();
        git(&src, &["add", "f"]);
        git(&src, &["commit", "-qm", "f"]);
        git(&src, &["checkout", "-q", "-b", "other"]);
        std::fs::write(src.join("f"), "line1\nother\n").unwrap();
        git(&src, &["commit", "-qam", "other edits f"]);
        git(&src, &["checkout", "-q", "main"]);
        let r = fx.root.join("repo");
        let url = format!("file://{}", src.display());
        git(
            fx.dir.path(),
            &[
                "-c",
                "protocol.file.allow=always",
                "clone",
                "-q",
                "--filter=blob:none",
                &url,
                r.to_str().unwrap(),
            ],
        );
        git(&r, &["branch", "-q", "other", "origin/other"]);
        r
    }

    /// Far more branches than fit on one command line. The cherry-pick check
    /// passes revisions through stdin, so it still works.
    #[test]
    fn cherry_pick_check_works_past_the_command_line_limit() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let base = head_of(&r);
        let wt = detached(&r, "agent-many");
        commit(&wt, "agent-work");
        let id = head_of(&wt);
        pick_onto(&r, "main", &[&id]);
        let mut packed = String::from("# pack-refs with: peeled fully-peeled sorted \n");
        for i in 0..20_000 {
            packed.push_str(&format!("{base} refs/heads/many/{i:05}\n"));
        }
        std::fs::write(r.join(".git/packed-refs"), packed).unwrap();
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(
            reason_of(&found, "agent-many"),
            "cherry-picked to another branch, idle 24 h"
        );
    }

    /// Reading merge records fails for a branch that no longer exists, so the
    /// reason names the branch. A deleted object in the branch's history does
    /// not reach this fallback on every git: on 2.56, `for-each-ref
    /// --contains` fails on it first, and the worktree is kept.
    #[test]
    fn unreadable_merge_records_fall_back_to_naming_the_branch() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "feat");
        commit(&wt, "work");
        let t = task(14, vec![]);
        let listed = t.worktrees(&r).unwrap();
        let gone = ["gone".to_string()];
        assert!(t.merge_evidence(&r, &listed[1].head, &gone).is_err());
        assert_eq!(t.held_wording(&r, &listed[1], &gone, "gone"), "on gone");
    }

    /// The branch holding HEAD merged in a commit whose object is gone. On
    /// git 2.53 and 2.54, `for-each-ref --contains` reads past it, and the
    /// worktree is done on that branch. On 2.56 it fails, and the worktree is
    /// kept.
    /// Either way the scan succeeds and claims no merge it cannot read.
    #[test]
    fn a_missing_object_in_a_holding_branch_never_reads_as_merged() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "feat");
        commit(&wt, "work");
        git(&r, &["checkout", "-q", "-b", "side", "main"]);
        commit_only(&r, "side-work");
        let side = head_of(&r);
        git(&r, &["checkout", "-q", "-b", "stacked", "feat"]);
        git(&r, &["merge", "-q", "--no-ff", "-m", "merge side", "side"]);
        git(&r, &["checkout", "-q", "main"]);
        git(&r, &["branch", "-q", "-D", "side"]);
        std::fs::remove_file(r.join(".git/objects").join(&side[..2]).join(&side[2..])).unwrap();
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        let reasons: Vec<&str> = found.iter().map(|c| c.reason.as_str()).collect();
        assert!(
            reasons.is_empty() || reasons == ["on stacked, idle 24 h"],
            "{found:?}"
        );
    }

    /// Without `--`, git reads a ref that does not exist as a path when a file
    /// of that name exists, and answers as if the ref held nothing.
    #[test]
    fn a_missing_branch_is_an_error_rather_than_a_path() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let head = head_of(&r);
        std::fs::create_dir_all(r.join("refs/heads")).unwrap();
        std::fs::write(r.join("refs/heads/gone"), "a file, not a branch").unwrap();
        let t = task(14, vec![]);
        let gone = ["gone".to_string()];
        assert!(t.merge_commit_of(&r, &head, &gone).is_err());
        assert!(t.reflog_merged_into(&r, &head, &gone).is_err());
        assert!(t.unique_commits(&r, &head, &["refs/heads/gone"]).is_err());
        assert!(
            t.copied_commits(&r, &[head.as_str()], &["refs/heads/gone"])
                .is_err()
        );
    }

    /// Two worktrees found done because other branches held their HEADs.
    /// Those branches are deleted before the run. One worktree is pushed.
    #[test]
    fn run_refuses_a_worktree_that_is_no_longer_done() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        add_origin(&fx, &r);
        let local = worktree(&r, "local");
        commit(&local, "local-work");
        git(&r, &["branch", "local-copy", "local"]);
        let pushed = worktree(&r, "pushed");
        commit(&pushed, "pushed-work");
        git(&pushed, &["push", "-q", "-u", "origin", "pushed"]);
        git(&r, &["branch", "pushed-copy", "pushed"]);
        age(&fx, &local, 1);
        age(&fx, &pushed, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["local", "pushed"]);
        git(&r, &["branch", "-q", "-D", "local-copy", "pushed-copy"]);
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        let why = |name: &str| {
            report
                .failed
                .iter()
                .find(|(p, _)| p.ends_with(name))
                .map(|(_, why)| why.as_str())
                .unwrap()
        };
        assert_eq!(why("local"), "removing it could now lose commits");
        assert_eq!(
            why("pushed"),
            "is no longer done, so it waits for stale_after"
        );
    }

    /// An empty commit writes only to the repo's git dir, so the check for
    /// files written during the run cannot see it. On a detached HEAD, no
    /// branch holds it. Judging the worktree again keeps it.
    #[test]
    fn run_refuses_a_worktree_that_gained_a_commit_after_the_scan() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "late-commit");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(reason_of(&found, "late-commit"), "on main, idle 24 h");
        git(&wt, &["commit", "-q", "--allow-empty", "-m", "late"]);
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(report.failed[0].1, "removing it could now lose commits");
        assert!(wt.exists());
    }

    /// A commit on top of main that no branch holds. The main worktree makes
    /// it on a detached HEAD, then returns to main.
    fn unbranched_commit(repo: &Path) -> String {
        git(repo, &["checkout", "-q", "--detach", "main"]);
        commit_only(repo, "elsewhere");
        let id = head_of(repo);
        git(repo, &["checkout", "-q", "main"]);
        assert!(!on_a_branch(repo, &id));
        id
    }

    #[test]
    fn reads_commits_made_here_from_a_head_reflog() {
        let [a, b, c, d, e, f, g, h] =
            ["a", "b", "c", "d", "e", "f", "g", "h"].map(|x| x.repeat(40));
        let raw = [
            format!("{a}\tcheckout: moving from {b} to main"),
            format!("{b}\tcommit (amend): x"),
            format!("{c}\tcommit: x"),
            // An empty message after the first entry, as `update-ref` writes.
            format!("{h}\t"),
            format!("{d}\treset: moving to HEAD"),
            format!("{e}\tmerge topic: Fast-forward"),
            format!("{f}\tpull origin main: Fast-forward"),
            format!("{g}\trebase (finish): returning to refs/heads/feat"),
            format!("{g}\trebase (pick): x"),
            format!("{d}\trebase -i (start): checkout main"),
            format!("{b}\tcherry-pick: x"),
            format!("{a}\tfrobnicate: something git may add later"),
            // The entry `git worktree add` writes, at the commit in `created`.
            format!("{d}\t"),
        ]
        .join("\n");
        let created = HashSet::from([d.clone()]);
        assert_eq!(
            made_here(&raw, &created).unwrap(),
            vec![b.as_str(), c.as_str(), h.as_str(), g.as_str(), a.as_str()]
        );
        // Without the creation entry, its commit counts as made here too.
        assert_eq!(made_here(&raw, &HashSet::new()).unwrap().len(), 6);
        assert!(made_here("no tab here\n", &created).is_err());
    }

    #[test]
    fn finds_the_creation_entries_of_a_raw_reflog() {
        let zero = "0".repeat(40);
        let [a, b, c] = ["a", "b", "c"].map(|x| x.repeat(40));
        let who = "T <t@example.com> 1792733465 +1100";
        let raw = [
            // Created by `git worktree add`: no tab when the message is empty.
            format!("{zero} {a} {who}"),
            // Plumbing without `-m`: empty message, but the old value is real.
            format!("{a} {b} {who}"),
            format!("{b} {a} {who}\tcheckout: moving from {b} to main"),
            // An empty message after a tab, and a SHA-256 repo's zero id.
            format!("{} {} {who}\t", "0".repeat(64), "c".repeat(64)),
            // A zero old value with a message is not a creation.
            format!("{zero} {c} {who}\tbranch: Created from main"),
            "garbage".to_string(),
            format!("{zero} not-an-id {who}"),
        ]
        .join("\n");
        let sha256 = "c".repeat(64);
        assert_eq!(
            creation_ids(&raw),
            HashSet::from([a.as_str(), sha256.as_str()])
        );
    }

    /// A detached worktree makes a commit, then checks out main. Only the
    /// HEAD reflog reaches the commit, and removal deletes that reflog.
    #[test]
    fn commit_left_behind_by_a_checkout_waits_for_stale_after() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "left-behind");
        commit(&wt, "draft");
        git(&wt, &["checkout", "-q", "--detach", "main"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "not stale yet: {found:?}");
        age(&fx, &wt, 20);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(
            reason_of(&found, "left-behind"),
            "has commits on no branch, idle 20 days"
        );
        // Judged again, it still waited for stale_after, so it goes.
        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");
        assert!(!wt.exists());
    }

    /// The shape of a real agent worktree: added, reset, then two checkouts,
    /// the first of a commit no branch holds. It made nothing, so it is done.
    #[test]
    fn commits_only_checked_out_do_not_count() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let visited = unbranched_commit(&r);
        let wt = detached(&r, "visitor");
        git(&wt, &["reset", "-q", "--hard", "HEAD"]);
        git(&wt, &["checkout", "-q", "--detach", &visited]);
        git(&wt, &["checkout", "-q", "--detach", "main"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(reason_of(&found, "visitor"), "on main, idle 24 h");
    }

    /// Rewording a commit changes no content, so the draft's patch id matches
    /// the reworded commit, which a branch holds.
    #[test]
    fn message_only_amend_counts_as_a_copy_of_its_draft() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "reworded");
        commit(&wt, "x");
        git(&wt, &["commit", "--amend", "-qm", "x, reworded"]);
        git(&r, &["branch", "keep", &head_of(&wt)]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(reason_of(&found, "reworded"), "on keep, idle 24 h");
    }

    #[test]
    fn content_amend_leaves_a_draft_that_waits_for_stale_after() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "redrafted");
        commit(&wt, "x");
        std::fs::write(wt.join("x"), "x, changed").unwrap();
        git(&wt, &["commit", "--amend", "-qam", "x"]);
        git(&r, &["branch", "keep", &head_of(&wt)]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "not stale yet: {found:?}");
        age(&fx, &wt, 20);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(
            reason_of(&found, "redrafted"),
            "has commits on no branch, idle 20 days"
        );
    }

    /// The commits made before a rebase are on no branch, but the rebased
    /// copies that main now holds match them.
    #[test]
    fn commits_replaced_by_a_rebase_count_when_their_copies_are_on_a_branch() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "rebased");
        commit(&wt, "f1");
        commit(&wt, "f2");
        commit_only(&r, "main-moves");
        git(&wt, &["rebase", "-q", "main"]);
        git(&r, &["merge", "-q", "--ff-only", "rebased"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        let reason = reason_of(&found, "rebased");
        assert!(reason.starts_with("merged into main"), "{reason}");
    }

    /// A reflog message Picard does not know counts as a commit made here.
    #[test]
    fn unknown_reflog_message_counts_as_a_commit_made_here() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let other = unbranched_commit(&r);
        let wt = detached(&r, "odd");
        git(
            &wt,
            &["update-ref", "-m", "frobnicate: moved", "HEAD", &other],
        );
        git(&wt, &["checkout", "-q", "--detach", "main"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "not stale yet: {found:?}");
        age(&fx, &wt, 20);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(
            reason_of(&found, "odd"),
            "has commits on no branch, idle 20 days"
        );
    }

    /// With no reflog there is nothing to read, so the rules apply as they
    /// would without this check. Such a commit is then lost on removal.
    #[test]
    fn worktree_without_a_head_reflog_is_judged_by_its_head_alone() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "no-reflog");
        commit(&wt, "draft");
        git(&wt, &["checkout", "-q", "--detach", "main"]);
        std::fs::remove_file(r.join(".git/worktrees/no-reflog/logs/HEAD")).unwrap();
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(reason_of(&found, "no-reflog"), "on main, idle 24 h");
    }

    /// `refs/worktree/` lives in the worktree's git dir, so removal deletes
    /// it. A ref there to a commit no branch holds keeps the worktree. One to
    /// a commit main holds does not.
    #[test]
    fn worktree_ref_holding_an_unbranched_commit_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let other = unbranched_commit(&r);
        let keeper = detached(&r, "keeper");
        git(&keeper, &["update-ref", "refs/worktree/keep", &other]);
        let fine = detached(&r, "fine");
        git(&fine, &["update-ref", "refs/worktree/on-main", "main"]);
        age(&fx, &keeper, 60);
        age(&fx, &fine, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["fine"]);
    }

    #[test]
    fn run_judges_the_reflog_and_worktree_refs_again() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let other = unbranched_commit(&r);
        let drafted = detached(&r, "late-draft");
        let referenced = detached(&r, "late-ref");
        age(&fx, &drafted, 1);
        age(&fx, &referenced, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["late-draft", "late-ref"]);
        // Neither step writes to the worktree folder.
        git(&drafted, &["commit", "-q", "--allow-empty", "-m", "draft"]);
        git(&drafted, &["checkout", "-q", "--detach", "main"]);
        git(&referenced, &["update-ref", "refs/worktree/keep", &other]);
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        let why = |name: &str| {
            report
                .failed
                .iter()
                .find(|(p, _)| p.ends_with(name))
                .map(|(_, why)| why.as_str())
                .unwrap()
        };
        assert_eq!(
            why("late-draft"),
            "is no longer done, so it waits for stale_after"
        );
        assert_eq!(why("late-ref"), "removing it could now lose commits");
    }

    #[test]
    fn paused_notes_merge_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "noter");
        git(&wt, &["notes", "add", "-m", "base note", "HEAD"]);
        git(
            &wt,
            &["notes", "--ref=other", "add", "-m", "other note", "HEAD"],
        );
        git(
            &wt,
            &["notes", "--ref=other", "append", "-m", "more", "HEAD"],
        );
        git(&wt, &["notes", "append", "-m", "mine", "HEAD"]);
        assert!(
            !git_ok(&wt, &["notes", "merge", "-s", "manual", "other"]),
            "the notes merge must stop on its conflict"
        );
        age(&fx, &wt, 1);
        assert_eq!(
            GitCmd::default().operation_in_progress(&wt).unwrap(),
            Some("a notes merge")
        );
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    /// The last check before `git worktree remove`. Nothing between the
    /// re-check and removal can be paused in a test, so this calls the check
    /// directly, after HEAD moved past the entry it was given.
    #[test]
    fn removal_refuses_a_head_that_moved_after_it_was_checked() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "moving");
        let t = task(14, vec![]);
        let listed = t.worktrees(&r).unwrap();
        let entry = listed[1].clone();
        assert_eq!(t.head_unmoved(&entry), Ok(()));
        commit(&wt, "moved");
        assert_eq!(
            t.head_unmoved(&entry),
            Err("HEAD moved since it was checked".to_string())
        );
    }

    /// Asserts `name` is kept while fresh, then found after `stale_after`
    /// because it made commits that are on no branch.
    fn waits_for_its_unbranched_commits(fx: &Fixture, t: &GitWorktrees, wt: &Path, name: &str) {
        age(fx, wt, 1);
        let found = t.scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "not stale yet: {found:?}");
        age(fx, wt, 20);
        let found = t.scan(&fx.ctx()).unwrap();
        assert_eq!(
            reason_of(&found, name),
            "has commits on no branch, idle 20 days"
        );
    }

    /// `git update-ref HEAD` without `-m` writes an empty reflog message, as
    /// `git worktree add` does. Only the first entry is the worktree's own
    /// creation, so a later empty one counts as a commit made here.
    #[test]
    fn plumbing_commit_with_an_empty_reflog_message_waits_for_stale_after() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "plumbed");
        std::fs::write(wt.join("plumbing"), "made by plumbing").unwrap();
        git(&wt, &["add", "plumbing"]);
        let tree = git(&wt, &["write-tree"]).trim().to_string();
        let id = git(&wt, &["commit-tree", &tree, "-p", "HEAD", "-m", "plumbing"]);
        git(&wt, &["update-ref", "HEAD", id.trim()]);
        git(&wt, &["checkout", "-q", "--detach", "main"]);
        waits_for_its_unbranched_commits(&fx, &task(14, vec![]), &wt, "plumbed");
    }

    /// The HEAD reflog file of the worktree `name` in `repo`.
    fn head_log(repo: &Path, name: &str) -> PathBuf {
        repo.join(".git/worktrees").join(name).join("logs/HEAD")
    }

    /// A symlink at `logs/HEAD` is never followed, even to a file that holds
    /// a creation entry.
    #[test]
    fn creation_commits_ignore_a_symlinked_reflog() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "linked-log");
        let t = task(14, vec![]);
        assert_eq!(
            t.creation_commits(&wt).unwrap(),
            HashSet::from([head_of(&wt)])
        );
        let log = head_log(&r, "linked-log");
        let real = fx.dir.path().join("real-log");
        std::fs::rename(&log, &real).unwrap();
        std::os::unix::fs::symlink(&real, &log).unwrap();
        assert!(t.creation_commits(&wt).unwrap().is_empty());
    }

    /// A FIFO with no writer at `logs/HEAD` must not block the scan. The
    /// check runs on a thread with a deadline, so a regression fails the test
    /// rather than hanging it.
    #[test]
    fn creation_commits_do_not_block_on_a_fifo() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "fifo-log");
        let log = head_log(&r, "fifo-log");
        std::fs::remove_file(&log).unwrap();
        assert!(Command::new("mkfifo").arg(&log).status().unwrap().success());
        let t = task(14, vec![]);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(t.creation_commits(&wt).map_err(|e| format!("{e:#}")));
        });
        let result = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("creation_commits blocked on a FIFO");
        assert_eq!(result, Ok(HashSet::new()));
    }

    #[test]
    fn reads_only_a_plain_file_within_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ten");
        std::fs::write(&file, b"0123456789").unwrap();
        assert_eq!(
            read_small_file(&file, 10).unwrap(),
            Some(b"0123456789".to_vec())
        );
        assert_eq!(read_small_file(&file, 9).unwrap(), None);
        assert_eq!(read_small_file(dir.path(), 10).unwrap(), None);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(read_small_file(&link, 10).is_err());
    }

    /// Once gc has expired the entry `git worktree add` wrote, a plumbing
    /// entry with an empty message is the oldest one left. Its old value is
    /// the commit HEAD left, not all zeros, so it still counts as made here.
    #[test]
    fn plumbing_commit_after_the_reflog_expired_waits_for_stale_after() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "expired");
        git(
            &wt,
            &[
                "reflog",
                "expire",
                "--expire=all",
                "--expire-unreachable=all",
                "--all",
            ],
        );
        let log = r.join(".git/worktrees/expired/logs/HEAD");
        assert_eq!(std::fs::metadata(&log).unwrap().len(), 0);
        std::fs::write(wt.join("plumbing"), "made by plumbing").unwrap();
        git(&wt, &["add", "plumbing"]);
        let tree = git(&wt, &["write-tree"]).trim().to_string();
        let id = git(&wt, &["commit-tree", &tree, "-p", "HEAD", "-m", "plumbing"]);
        git(&wt, &["update-ref", "HEAD", id.trim()]);
        git(&wt, &["checkout", "-q", "--detach", "main"]);
        waits_for_its_unbranched_commits(&fx, &task(14, vec![]), &wt, "expired");
    }

    /// A worktree created at a commit that no branch holds. `git worktree
    /// add` wrote that entry, with an all-zero old value, so the commit was
    /// only checked out.
    #[test]
    fn worktree_created_at_an_unbranched_commit_did_not_make_it() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let start = unbranched_commit(&r);
        let wt = r.join(".claude/worktrees/started-elsewhere");
        git(
            &r,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                wt.to_str().unwrap(),
                &start,
            ],
        );
        git(&wt, &["checkout", "-q", "--detach", "main"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(reason_of(&found, "started-elsewhere"), "on main, idle 24 h");
    }

    /// The copy check for a commit made here fails in a blobless clone. Not
    /// finding a copy only makes the worktree wait, so it still goes.
    #[test]
    fn reflog_copy_check_error_makes_the_worktree_wait() {
        let fx = Fixture::new(&[]);
        let r = blobless_clone(&fx);
        let wt = detached(&r, "drafter");
        std::fs::write(wt.join("f"), "line1\ndraft\n").unwrap();
        git(&wt, &["commit", "-qam", "draft edits f"]);
        git(&wt, &["checkout", "-q", "--detach", "main"]);
        waits_for_its_unbranched_commits(&fx, &task(14, vec![]), &wt, "drafter");
    }

    /// One draft and two other branches make two ranges, over a limit of one.
    /// With the usual limit, the reworded draft's copy on `keep` counts.
    #[test]
    fn reflog_copy_check_over_its_limit_makes_the_worktree_wait() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "limited");
        commit(&wt, "x");
        git(&wt, &["commit", "--amend", "-qm", "x, reworded"]);
        git(&r, &["branch", "keep", &head_of(&wt)]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(reason_of(&found, "limited"), "on keep, idle 24 h");
        let limited = task(14, vec![]).with_reflog_copy_limit(1);
        waits_for_its_unbranched_commits(&fx, &limited, &wt, "limited");
    }

    /// A ref left in `refs/bisect/` after the bisect state files are gone.
    #[test]
    fn leftover_bisect_ref_holding_an_unbranched_commit_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let other = unbranched_commit(&r);
        let wt = detached(&r, "bisect-leftover");
        git(&wt, &["update-ref", "refs/bisect/bad", &other]);
        assert_eq!(GitCmd::default().operation_in_progress(&wt).unwrap(), None);
        age(&fx, &wt, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn worktree_ref_to_a_tag_object_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = detached(&r, "tagged");
        git(&r, &["tag", "-a", "-m", "a tag", "short-lived", "main"]);
        let tag = git(&r, &["rev-parse", "short-lived"]).trim().to_string();
        git(&r, &["tag", "-d", "short-lived"]);
        git(&wt, &["update-ref", "refs/worktree/tagged", &tag]);
        age(&fx, &wt, 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    /// A fixup rebase folds two commits into one. Main holds the result, but
    /// neither original has a copy, so the worktree waits.
    #[test]
    fn fixup_rebase_leaves_originals_without_a_copy_and_waits_for_stale_after() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "squashed");
        commit(&wt, "f1");
        commit(&wt, "f2");
        let fixup = todo_editor(fx.dir.path(), "fixup-second.sh", "2s/^pick/fixup/");
        let editor = format!("sequence.editor={}", fixup.display());
        git(&wt, &["-c", &editor, "rebase", "-i", "main"]);
        git(&r, &["merge", "-q", "--ff-only", "squashed"]);
        waits_for_its_unbranched_commits(&fx, &task(14, vec![]), &wt, "squashed");
    }

    /// A pull that merges makes a commit here. Once main holds it, it counts.
    #[test]
    fn merge_made_by_a_pull_counts_once_a_branch_holds_it() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "puller");
        commit(&wt, "p1");
        git(&r, &["checkout", "-q", "-b", "side", "main"]);
        commit_only(&r, "s1");
        git(&r, &["checkout", "-q", "main"]);
        git(
            &wt,
            &["pull", "-q", "--no-rebase", "--no-edit", ".", "side"],
        );
        git(&r, &["merge", "-q", "--ff-only", "puller"]);
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        let reason = reason_of(&found, "puller");
        assert!(reason.starts_with("merged into main"), "{reason}");
    }

    /// A detached worktree with a commit no branch holds, and a repo that
    /// rewrites `main`'s history to claim that commit as a parent.
    fn detached_commit_claimed_by_main(fx: &Fixture, name: &str) -> (PathBuf, PathBuf, String) {
        let r = repo(fx);
        let wt = r.join(".claude/worktrees").join(name);
        git(
            &r,
            &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()],
        );
        commit(&wt, "orphan-work");
        let x = git(&wt, &["rev-parse", "HEAD"]).trim().to_string();
        (r, wt, x)
    }

    #[test]
    fn replace_ref_cannot_make_a_commit_look_merged() {
        let fx = Fixture::new(&[]);
        let (r, wt, x) = detached_commit_claimed_by_main(&fx, "replaced");
        git(&r, &["replace", "--graft", "main", &x]);
        age(&fx, &wt, 30);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn grafts_keep_the_worktree() {
        let fx = Fixture::new(&[]);
        let (r, wt, x) = detached_commit_claimed_by_main(&fx, "grafted");
        let main = git(&r, &["rev-parse", "main"]);
        std::fs::write(r.join(".git/info/grafts"), format!("{} {x}\n", main.trim())).unwrap();
        age(&fx, &wt, 30);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
        assert_eq!(
            refusal(&wt),
            "repo has info/grafts, which can make history look merged"
        );
    }

    #[test]
    fn reads_the_branch_from_a_reflog_merge_line() {
        let head = "a".repeat(40);
        let line = |id: &str, subject: &str| format!("{id}\trefs/heads/fix/x@y@{{3}}\t{subject}");
        assert_eq!(
            reflog_merge_branch(&line(&head, "merge fix/z: Fast-forward"), &head),
            Some("fix/x@y")
        );
        assert_eq!(
            reflog_merge_branch(&line(&head, "branch: Created from main"), &head),
            None
        );
        assert_eq!(
            reflog_merge_branch(&line(&"b".repeat(40), "merge z: Fast-forward"), &head),
            None
        );
        assert_eq!(reflog_merge_branch("garbage", &head), None);
    }

    #[test]
    fn main_worktree_is_never_a_candidate() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        fx.age("repo", 60);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.iter().all(|c| c.path != r), "{found:?}");
    }

    #[test]
    fn worktree_outside_the_roots_is_ignored() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let outside = fx.dir.path().join("elsewhere");
        git(
            &r,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "outside",
                outside.to_str().unwrap(),
            ],
        );
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
        assert!(outside.exists());
    }

    #[test]
    fn run_refuses_a_worktree_that_became_dirty() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "late-edit");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(found.len(), 1);
        std::fs::write(wt.join("README"), "edited after scan").unwrap();
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty());
        assert_eq!(report.failed[0].1, "now has uncommitted changes");
        assert!(wt.exists());
    }

    #[test]
    fn scan_fails_when_in_use_cannot_be_checked() {
        let fx = Fixture::new(&[]);
        repo(&fx);
        let t = GitWorktrees::new(
            GitCmd::default(),
            days(14),
            Duration::from_secs(1800),
            Arc::new(|| anyhow::bail!("lsof broke")),
        );
        assert!(t.scan(&fx.ctx()).is_err());
    }

    /// Writes an executable script that creates `marker` when run.
    fn tripwire(dir: &Path, marker: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("tripwire.sh");
        std::fs::write(
            &script,
            format!("#!/bin/sh\ntouch '{}'\ncat\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[test]
    fn repo_fsmonitor_is_never_run() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let wt = worktree(&r, "fsmon");
        let marker = fx.dir.path().join("fsmonitor-ran");
        let script = tripwire(fx.dir.path(), &marker);
        git(&r, &["config", "core.fsmonitor", script.to_str().unwrap()]);
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        t.run(&ctx, &found);
        assert!(!marker.exists(), "repo-configured fsmonitor was executed");
    }

    #[test]
    fn worktree_with_repo_filter_is_skipped_and_filter_never_runs() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        let marker = fx.dir.path().join("filter-ran");
        let script = tripwire(fx.dir.path(), &marker);
        std::fs::write(r.join(".gitattributes"), "* filter=evil\n").unwrap();
        git(&r, &["add", ".gitattributes"]);
        git(&r, &["commit", "-qm", "attrs"]);
        let wt = worktree(&r, "filtered");
        git(
            &r,
            &["config", "filter.evil.clean", script.to_str().unwrap()],
        );
        // Stale timestamps make status re-read file contents, which runs clean filters.
        age(&fx, &wt, 1);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
        assert!(!marker.exists(), "repo-configured filter was executed");
    }

    #[test]
    fn worktree_with_submodule_is_skipped_and_submodule_filter_never_runs() {
        let fx = Fixture::new(&[]);
        let marker = fx.dir.path().join("submodule-filter-ran");
        let script = tripwire(fx.dir.path(), &marker);

        // A library repo whose files go through a filter named "evil".
        let lib = fx.dir.path().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        git(&lib, &["init", "-q"]);
        std::fs::write(lib.join(".gitattributes"), "* filter=evil\n").unwrap();
        commit(&lib, "lib.txt");

        let r = repo(&fx);
        let file_ok = ["-c", "protocol.file.allow=always"];
        git(
            &r,
            &[
                &file_ok[..],
                &[
                    "submodule",
                    "add",
                    "-q",
                    lib.to_str().unwrap(),
                    "vendor/lib",
                ],
            ]
            .concat(),
        );
        git(&r, &["commit", "-qm", "add submodule"]);
        let wt = worktree(&r, "with-sub");
        git(
            &wt,
            &[&file_ok[..], &["submodule", "update", "-q", "--init"]].concat(),
        );
        // The filter lives only in the submodule's own config.
        git(
            &wt.join("vendor/lib"),
            &["config", "filter.evil.clean", script.to_str().unwrap()],
        );
        age(&fx, &wt, 1);

        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(!marker.exists(), "submodule-configured filter was executed");
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(
            refusal(&wt),
            "submodule vendor/lib config defines filters that git could run: filter.evil.clean"
        );
        assert!(!marker.exists(), "submodule-configured filter was executed");
    }

    /// Claude Code's agent worktrees have a submodule in the index but never
    /// check it out, so its folder is empty and git can remove the worktree.
    #[test]
    fn worktree_with_unchecked_out_submodule_is_removed() {
        let fx = Fixture::new(&[]);
        let lib = fx.dir.path().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        git(&lib, &["init", "-q"]);
        commit(&lib, "lib.txt");

        let r = repo(&fx);
        git(
            &r,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                lib.to_str().unwrap(),
                "vendor/lib",
            ],
        );
        git(&r, &["commit", "-qm", "add submodule"]);
        let wt = worktree(&r, "agent-sub");
        assert!(wt.join(".gitmodules").exists());
        assert_eq!(std::fs::read_dir(wt.join("vendor/lib")).unwrap().count(), 0);
        age(&fx, &wt, 1);

        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["agent-sub"]);
        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");
        assert!(!wt.exists());
    }

    /// Files in a gitlink folder that is not checked out do not show in `git
    /// status`, and `git worktree remove` would delete them.
    #[test]
    fn worktree_with_files_in_unchecked_out_submodule_folder_is_kept() {
        let fx = Fixture::new(&[]);
        let lib = fx.dir.path().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        git(&lib, &["init", "-q"]);
        commit(&lib, "lib.txt");

        let r = repo(&fx);
        git(
            &r,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                lib.to_str().unwrap(),
                "vendor/lib",
            ],
        );
        git(&r, &["commit", "-qm", "add submodule"]);
        let wt = worktree(&r, "stray-files");
        std::fs::write(wt.join("vendor/lib/notes.txt"), "mine").unwrap();
        age(&fx, &wt, 1);

        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    /// A repo whose main branch has a submodule at `vendor/lib`. The library
    /// sits outside the roots and is the submodule's `origin`, so a fresh
    /// checkout's commit is on a remote branch.
    fn repo_with_submodule(fx: &Fixture) -> PathBuf {
        let lib = fx.dir.path().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        git(&lib, &["init", "-q"]);
        commit(&lib, "lib.txt");
        let r = repo(fx);
        git(
            &r,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                lib.to_str().unwrap(),
                "vendor/lib",
            ],
        );
        git(&r, &["commit", "-qm", "add submodule"]);
        r
    }

    /// A worktree of `repo` with its submodule checked out.
    fn worktree_with_checkout(repo: &Path, name: &str) -> PathBuf {
        let wt = worktree(repo, name);
        git(
            &wt,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "update",
                "-q",
                "--init",
            ],
        );
        wt
    }

    /// Why `unsafe_to_inspect` refuses `wt`. Asserting the reason shows a
    /// worktree is kept by the submodule check, not by some other failure.
    fn refusal(wt: &Path) -> String {
        GitCmd::default()
            .unsafe_to_inspect(wt)
            .unwrap()
            .unwrap_or_else(|| panic!("{} was not refused", wt.display()))
    }

    #[test]
    fn clean_checked_out_submodule_on_its_remote_is_removed() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let wt = worktree_with_checkout(&r, "with-lib");
        assert!(wt.join("vendor/lib/lib.txt").exists());
        age(&fx, &wt, 1);

        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(names(&found), vec!["with-lib"]);
        let report = t.run(&ctx, &found);
        assert_eq!(report.removed.len(), 1, "{report:?}");
        assert!(!wt.exists());
        assert!(
            !r.join(".git/worktrees/with-lib").exists(),
            "admin folder must go too"
        );
    }

    #[test]
    fn submodule_commit_on_no_remote_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let wt = worktree_with_checkout(&r, "sub-commit");
        // The superproject's status ignores submodules, so only the submodule
        // check can see this commit.
        commit(&wt.join("vendor/lib"), "local-only.txt");
        age(&fx, &wt, 30);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
        assert!(refusal(&wt).ends_with("has 1 commit(s) that are on no remote branch"));
    }

    #[test]
    fn submodule_stash_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let wt = worktree_with_checkout(&r, "sub-stash");
        let sub = wt.join("vendor/lib");
        std::fs::write(sub.join("lib.txt"), "stashed edit").unwrap();
        git(&sub, &["stash", "-q"]);
        age(&fx, &wt, 30);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
        assert!(
            refusal(&wt).contains("on no remote branch"),
            "{}",
            refusal(&wt)
        );
    }

    #[test]
    fn dirty_or_untracked_submodule_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let dirty = worktree_with_checkout(&r, "sub-dirty");
        std::fs::write(dirty.join("vendor/lib/lib.txt"), "changed").unwrap();
        let untracked = worktree_with_checkout(&r, "sub-untracked");
        std::fs::write(untracked.join("vendor/lib/notes.txt"), "mine").unwrap();
        age(&fx, &dirty, 30);
        age(&fx, &untracked, 30);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
        for wt in [&dirty, &untracked] {
            assert_eq!(refusal(wt), "submodule vendor/lib has uncommitted changes");
        }
    }

    #[test]
    fn deinitialised_submodule_repo_with_a_local_commit_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let wt = worktree_with_checkout(&r, "sub-deinit");
        commit(&wt.join("vendor/lib"), "local-only.txt");
        // Deinit empties the folder but keeps the submodule's repository.
        git(&wt, &["submodule", "deinit", "-q", "-f", "vendor/lib"]);
        assert_eq!(std::fs::read_dir(wt.join("vendor/lib")).unwrap().count(), 0);
        age(&fx, &wt, 30);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
        assert!(refusal(&wt).ends_with("has 1 commit(s) that are on no remote branch"));
    }

    #[test]
    fn run_refuses_when_a_submodule_gains_a_commit_after_the_scan() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let wt = worktree_with_checkout(&r, "sub-late");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(found.len(), 1);
        commit(&wt.join("vendor/lib"), "late.txt");
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert!(
            report.failed[0].1.contains("on no remote branch"),
            "{}",
            report.failed[0].1
        );
        assert!(wt.exists());
    }

    #[test]
    fn force_still_refuses_a_worktree_locked_after_the_scan() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let wt = worktree_with_checkout(&r, "sub-locked");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(found.len(), 1);
        git(&r, &["worktree", "lock", wt.to_str().unwrap()]);
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert!(
            report.failed[0].1.contains("locked"),
            "{}",
            report.failed[0].1
        );
        assert!(wt.exists());
    }

    #[test]
    fn submodule_with_submodules_of_its_own_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let inner = fx.dir.path().join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        git(&inner, &["init", "-q"]);
        commit(&inner, "inner.txt");
        let r = repo_with_submodule(&fx);
        let lib = fx.dir.path().join("lib");
        git(
            &lib,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                inner.to_str().unwrap(),
                "inner",
            ],
        );
        git(&lib, &["commit", "-qm", "add inner"]);
        let wt = worktree_with_checkout(&r, "sub-nested");
        let sub = wt.join("vendor/lib");
        git(&sub, &["fetch", "-q", "origin"]);
        git(&sub, &["checkout", "-q", "origin/main"]);
        assert_eq!(
            refusal(&wt),
            "submodule vendor/lib has submodules of its own"
        );
    }

    #[test]
    fn submodule_repo_with_submodules_of_its_own_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let wt = worktree_with_checkout(&r, "store-nested");
        git(&wt, &["submodule", "deinit", "-q", "vendor/lib"]);
        let store = r.join(".git/worktrees/store-nested/modules/vendor/lib");
        std::fs::create_dir_all(store.join("modules/inner")).unwrap();
        assert!(
            refusal(&wt).ends_with("has submodules of its own"),
            "{}",
            refusal(&wt)
        );
    }

    #[test]
    fn submodule_repo_without_a_remote_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let wt = worktree_with_checkout(&r, "no-remote");
        git(&wt.join("vendor/lib"), &["remote", "remove", "origin"]);
        age(&fx, &wt, 30);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
        assert!(
            refusal(&wt).contains("on no remote branch"),
            "{}",
            refusal(&wt)
        );
    }

    #[test]
    fn gitlink_folder_that_is_not_its_submodule_checkout_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        // Stray files where the checkout was.
        let stray = worktree_with_checkout(&r, "stray");
        git(&stray, &["submodule", "deinit", "-q", "vendor/lib"]);
        std::fs::write(stray.join("vendor/lib/notes.txt"), "mine").unwrap();
        // A repository of its own, with a .git folder rather than a .git file.
        let own = worktree_with_checkout(&r, "own-repo");
        git(&own, &["submodule", "deinit", "-q", "vendor/lib"]);
        git(&own.join("vendor/lib"), &["init", "-q"]);
        for wt in [&stray, &own] {
            assert_eq!(
                refusal(wt),
                "submodule vendor/lib is not empty and is not a submodule checkout"
            );
        }
    }

    #[test]
    fn gitlink_folder_borrowing_another_submodules_repo_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let lib = fx.dir.path().join("lib");
        git(
            &r,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                lib.to_str().unwrap(),
                "vendor/other",
            ],
        );
        git(&r, &["commit", "-qm", "second submodule"]);
        let wt = worktree_with_checkout(&r, "borrowed");
        // vendor/other now points at vendor/lib's repository, whose
        // core.worktree is vendor/lib, so status there never sees mine.txt.
        let borrowed = std::fs::read(wt.join("vendor/lib/.git")).unwrap();
        std::fs::write(wt.join("vendor/other/.git"), borrowed).unwrap();
        std::fs::write(wt.join("vendor/other/mine.txt"), "mine").unwrap();
        assert_eq!(
            refusal(&wt),
            "submodule vendor/other is not empty and is not a submodule checkout"
        );
    }

    #[test]
    fn untracked_files_hidden_by_config_still_keep_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        // Written to the shared repo config, so it applies to every worktree.
        git(&r, &["config", "status.showUntrackedFiles", "no"]);
        let top = worktree(&r, "hidden-top");
        std::fs::write(top.join("notes.txt"), "mine").unwrap();
        let sub = worktree_with_checkout(&r, "hidden-sub");
        git(
            &sub.join("vendor/lib"),
            &["config", "status.showUntrackedFiles", "no"],
        );
        std::fs::write(sub.join("vendor/lib/notes.txt"), "mine").unwrap();
        // Same repo config, nothing untracked: this one alone is a candidate.
        let control = worktree(&r, "hidden-control");
        age(&fx, &top, 30);
        age(&fx, &sub, 30);
        age(&fx, &control, 30);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["hidden-control"]);
        assert_eq!(
            refusal(&sub),
            "submodule vendor/lib has uncommitted changes"
        );
    }

    #[test]
    fn submodule_commit_only_in_the_reflog_keeps_the_worktree() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let wt = worktree_with_checkout(&r, "sub-reflog");
        let sub = wt.join("vendor/lib");
        let recorded = git(&sub, &["rev-parse", "HEAD"]);
        // Work on the detached HEAD, then return to the recorded commit as
        // `submodule update` would. Only the reflog still reaches the work.
        commit(&sub, "detached-work.txt");
        git(&sub, &["checkout", "-q", recorded.trim()]);
        age(&fx, &wt, 30);
        assert!(task(14, vec![]).scan(&fx.ctx()).unwrap().is_empty());
        assert!(
            refusal(&wt).contains("on no remote branch"),
            "{}",
            refusal(&wt)
        );
    }

    #[test]
    fn run_refuses_a_worktree_written_to_after_the_run_started() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        std::fs::write(r.join(".gitignore"), "*.log\n").unwrap();
        git(&r, &["add", ".gitignore"]);
        git(&r, &["commit", "-qm", "ignore logs"]);
        let wt = worktree(&r, "late-ignored");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(found.len(), 1);
        // Ignored, so status stays clean. Only the mtime check sees it.
        std::fs::write(wt.join("build.log"), "fresh").unwrap();
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(report.failed[0].1, "changed since the run started");
        assert!(wt.exists());
    }

    #[test]
    fn run_refuses_a_deep_write_after_the_run_started() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        std::fs::write(r.join(".gitignore"), "*.log\n").unwrap();
        git(&r, &["add", ".gitignore"]);
        git(&r, &["commit", "-qm", "ignore logs"]);
        let wt = worktree(&r, "late-deep");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(found.len(), 1);
        // Deeper than the scan's mtime walk reaches.
        let deep = wt.join("a/b/c/d/e/f/g/h");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("trace.log"), "fresh").unwrap();
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(report.failed[0].1, "changed since the run started");
    }

    #[test]
    fn run_refuses_a_write_in_a_submodule_repo_after_the_run_started() {
        let fx = Fixture::new(&[]);
        let r = repo_with_submodule(&fx);
        let wt = worktree_with_checkout(&r, "late-store");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(found.len(), 1);
        // Outside the worktree, in the repository `--force` would delete.
        let store = r.join(".git/worktrees/late-store/modules/vendor/lib");
        std::fs::write(store.join("description"), "touched").unwrap();
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(report.failed[0].1, "changed since the run started");
        assert!(wt.exists());
    }

    /// Ignores `.claude/` in every worktree of `repo`, as Claude Code does.
    fn ignore_claude_folder(repo: &Path) {
        std::fs::write(repo.join(".git/info/exclude"), ".claude/\n").unwrap();
    }

    #[test]
    fn worktree_holding_a_claude_worktree_is_kept() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        ignore_claude_folder(&r);
        let outer = worktree(&r, "outer");
        let inner = outer.join(".claude/worktrees/inner");
        git(
            &outer,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "inner",
                inner.to_str().unwrap(),
            ],
        );
        std::fs::write(inner.join("work.txt"), "untracked work").unwrap();
        age(&fx, &outer, 30);
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert!(!names(&found).contains(&"outer".to_string()), "{found:?}");
        let why = refusal(&outer);
        assert!(why.starts_with("holds another git checkout at"), "{why}");
        assert!(why.ends_with(".claude/worktrees/inner"), "{why}");
    }

    #[test]
    fn nested_checkout_named_like_build_output_is_still_found() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        ignore_claude_folder(&r);
        let outer = worktree(&r, "outer-target");
        let inner = outer.join(".claude/worktrees/target");
        git(
            &outer,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "target",
                inner.to_str().unwrap(),
            ],
        );
        let why = refusal(&outer);
        assert!(why.ends_with(".claude/worktrees/target"), "{why}");
    }

    #[test]
    fn agent_config_written_lately_does_not_keep_a_worktree_busy() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        ignore_claude_folder(&r);
        let wt = worktree(&r, "synced");
        age(&fx, &wt, 1);
        // An Automatic sync, moments ago. Ignored by git, so status is clean.
        std::fs::create_dir_all(wt.join(".claude/rules")).unwrap();
        std::fs::write(wt.join(".claude/rules/general.md"), "rules").unwrap();
        let found = task(14, vec![]).scan(&fx.ctx()).unwrap();
        assert_eq!(names(&found), vec!["synced"]);
    }

    #[test]
    fn agent_config_written_during_the_run_still_blocks_removal() {
        let fx = Fixture::new(&[]);
        let r = repo(&fx);
        ignore_claude_folder(&r);
        let wt = worktree(&r, "late-sync");
        age(&fx, &wt, 1);
        let t = task(14, vec![]);
        let ctx = fx.ctx();
        let found = t.scan(&ctx).unwrap();
        assert_eq!(found.len(), 1);
        // The last check before removal counts every file, agent config too.
        std::fs::create_dir_all(wt.join(".claude")).unwrap();
        std::fs::write(wt.join(".claude/settings.local.json"), "{}").unwrap();
        let report = t.run(&ctx, &found);
        assert!(report.removed.is_empty(), "{report:?}");
        assert_eq!(report.failed[0].1, "changed since the run started");
        assert!(wt.exists());
    }

    #[test]
    fn formats_idle() {
        assert_eq!(format_idle(Duration::from_secs(45 * 60)), "45 min");
        assert_eq!(format_idle(Duration::from_secs(5 * 3600)), "5 h");
        assert_eq!(format_idle(Duration::from_secs(3 * 86_400)), "3 days");
    }
}
