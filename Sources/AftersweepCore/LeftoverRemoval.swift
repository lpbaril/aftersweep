import Foundation

/// The rules `aftersweep-trash` applies before removing something an AI agent left behind. Nothing the agent says is
/// trusted: every path is classified again by `AgentLeftoverDetector`, every git fact is read again through the
/// hardened `GitRunner`, and anything that could hold work is saved (or refused) before a single file moves.
///
/// What it never does: delete permanently, run `git push`, `worktree prune`/`remove`, `clean`, `reset --hard`,
/// `branch -d/-D`, `gc`, or move an existing ref. The only refs it writes are new ones: a `aftersweep/kept/<name>`
/// branch in the main checkout, and `refs/aftersweep/stash/<n>` in its own temporary mirror of a clone it bundles.
///
/// The remover's policy should have `additionallyAllowed = LeftoverRemoval.verifier(...)`: folders are moved with
/// `Remover.moveToTrash`, so the policy's deny rules apply too, and without the verifier nothing here is removable.
public struct LeftoverRemoval {
    public typealias Outcome = (status: Int32, lines: [String], entries: [HistoryEntry])

    public let layout: Layout
    public let remover: Remover
    public let detector: AgentLeftoverDetector
    public let git: GitRunner

    public init(layout: Layout, remover: Remover, detector: AgentLeftoverDetector, git: GitRunner = .init()) {
        self.layout = layout; self.remover = remover; self.detector = detector; self.git = git
    }

    /// For `SafetyPolicy.additionallyAllowed`: true only for paths `remove` would accept (a verified leftover that is
    /// not in use, or ignored build output inside one or inside an idle main checkout).
    public static func verifier(detector: AgentLeftoverDetector, git: GitRunner = .init()) -> @Sendable (URL) -> Bool {
        let v = LeftoverVerifier(detector: detector, git: git)
        return { url in
            if case .accepted = v.verdict(url) { return true }
            return false
        }
    }

    static let rebuild = "Reinstall or rebuild (e.g. npm install, cargo build)"

    /// Removes one agent leftover, or refuses with the reason. Appends its history entry itself.
    public func remove(_ url: URL, saveChanges: Bool, reason: String, owner: String?, brief: String?,
                       now: Date) -> Outcome {
        remove(url, saveChanges: saveChanges, reason: reason, owner: owner, brief: brief, now: now,
               worktreeFlag: false, fallBack: false) ?? (1, ["Refused: \(url.path) — \(Self.notLeftover)"], [])
    }

    static let notLeftover = "not an agent leftover Aftersweep can verify"

    /// With `fallBack`, returns nil when `url` is missing or not an agent leftover, so the caller can treat it as
    /// an ordinary path. `worktreeFlag` is `--worktree`: anything but a worktree is then refused.
    func remove(_ url: URL, saveChanges: Bool, reason: String, owner: String?, brief: String?, now: Date,
                worktreeFlag: Bool, fallBack: Bool) -> Outcome? {
        guard FileManager.default.fileExists(atPath: url.path) || LeftoverVerifier.isSymlink(url) else {
            return fallBack ? nil : (1, ["Not found: \(url.path)"], [])
        }
        let item: AgentLeftover
        switch LeftoverVerifier(detector: detector, git: git).verdict(url) {
        case .notLeftover: return fallBack ? nil : refuse(url, Self.notLeftover)
        case .refused(let why): return refuse(url, why)
        case .accepted(let found): item = found
        }
        if worktreeFlag && item.kind != .worktree && item.kind != .orphanWorktree {
            return refuse(url, "not a linked git worktree (Aftersweep sees \(Self.describe(item.kind))); run it without --worktree")
        }
        // The policy's own deny rules, checked before anything is saved or created (the item was just verified; the
        // full check, verification included, runs again when `moveToTrash` moves it).
        var denyOnly = remover.policy
        let verified = item.url.path
        denyOnly.additionallyAllowed = { $0.path == verified }
        guard remover.policy.additionallyAllowed != nil, denyOnly.isRemovable(item.url) else {
            return refuse(item.url, "blocked by Aftersweep's safety rules")
        }
        let c = Context(reason: reason, owner: Self.ownerText(item, owner), brief: brief, now: now)
        switch item.kind {
        case .worktree: return removeWorktree(item, save: saveChanges, c)
        case .taskClone: return removeClone(item, save: saveChanges, c)
        case .regenerable: return trash(item, recovery: Self.rebuild, c)
        case .orphanWorktree, .taskFolder: return trash(item, recovery: HistoryDescriber.putBack, c)
        }
    }

    // MARK: Kinds

    private struct Context { let reason: String; let owner: String; let brief: String?; let now: Date }

    private func refuse(_ url: URL, _ why: String) -> Outcome { (1, ["Refused: \(url.path) — \(why)"], []) }

    private static func unknownFacts(_ problem: String) -> String {
        "git facts could not be read (\(problem)); ask the user"
    }

    private static func dirtyText(_ files: [String]) -> String {
        let shown = files.prefix(5).joined(separator: ", ")
        return "uncommitted or new files that aren't ignored (\(shown)\(files.count > 5 ? ", …" : ""))"
    }

    private func removeWorktree(_ item: AgentLeftover, save: Bool, _ c: Context) -> Outcome {
        let wt = item.url
        if let problem = item.gitProblem { return refuse(wt, Self.unknownFacts(problem)) }
        guard let main = item.project else { return refuse(wt, "its main checkout is unknown; ask the user") }
        let dirty = !item.dirtyFiles.isEmpty
        if dirty && !save {
            return refuse(wt, "it has \(Self.dirtyText(item.dirtyFiles)); ask the user, then pass --save-changes "
                              + "to save them before removing")
        }
        let admin: URL
        do {
            let entry = try trustedAdminEntry(worktree: wt, main: main)
            if entry.locked { return refuse(wt, "worktree is locked; ask the user") }
            admin = entry.admin
        } catch {
            return refuse(wt, "its git worktree entry could not be verified (\(error)); ask the user")
        }
        // Refs under refs/worktree/ live in the worktree's own entry and would go to the Trash with it.
        let own = git.run(["for-each-ref", "--format=%(refname)", "refs/worktree/"], in: wt)
        guard own.status == 0 else { return refuse(wt, "git could not list its refs; ask the user") }
        if !own.out.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return refuse(wt, "worktree has its own refs; ask the user")
        }
        // A rebase, merge, cherry-pick, revert or bisect keeps its state in the worktree's own entry.
        let busy = ["rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_LOG"]
            .contains { name in
                let u = admin.appendingPathComponent(name)
                return FileManager.default.fileExists(atPath: u.path) || LeftoverVerifier.isSymlink(u)
            }
        let ops = git.run(["for-each-ref", "--format=%(refname)", "refs/bisect/", "refs/rewritten/"], in: wt)
        guard ops.status == 0 else { return refuse(wt, "git could not list its refs; ask the user") }
        if busy || !ops.out.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return refuse(wt, "worktree has an operation in progress; ask the user")
        }
        // A detached head whose commits no branch reaches gets a new local branch, so they stay reachable.
        var head: String?, containing: [String] = []
        if item.detached {
            let h = git.run(["rev-parse", "--verify", "HEAD^{commit}"], in: wt)
            guard h.status == 0 else { return refuse(wt, "its head commit could not be read; ask the user") }
            let sha = h.out.trimmingCharacters(in: .whitespacesAndNewlines)
            let b = git.run(["branch", "--contains", sha, "--format=%(refname)"], in: main)
            guard b.status == 0 else { return refuse(wt, "could not tell which branches hold its commits; ask the user") }
            containing = b.out.split(separator: "\n").filter { $0.hasPrefix("refs/heads/") }.map { String($0.dropFirst(11)) }
            head = sha
        }

        // Every check passed: save, then keep, then trash.
        var lines: [String] = []
        var saved: Saved?
        if dirty {
            do { saved = try saveWork(of: wt, name: wt.lastPathComponent, bundle: false, changes: true, now: c.now) } catch {
                return (1, lines + ["Refused: \(wt.path) — its changes could not be saved (\(error)); nothing was removed"], [])
            }
            lines.append("Saved its uncommitted changes in \(saved!.folder.path)")
        }
        var restore = item.branch ?? head ?? item.head ?? "HEAD"
        var kept = item.branch ?? containing.first
        if let head, item.branch == nil, containing.isEmpty {
            do {
                let name = try createKeptBranch(for: wt.lastPathComponent, at: head, in: main)
                restore = name; kept = name
                lines.append("Kept its commits on the new local branch \(name)")
            } catch {
                return (1, lines + ["Refused: \(wt.path) — no branch could be created for its commits (\(error)); "
                                    + "nothing was removed"], [])
            }
        }

        let stats = FileMeasure.stats(of: wt)
        let found = FoundItem(url: wt, size: stats.size, lastModified: stats.lastModified, kind: "Agent worktree",
                              preselected: true)
        let result = remover.moveToTrash([found])
        guard result.failed.isEmpty, !result.removed.isEmpty, !FileManager.default.fileExists(atPath: wt.path) else {
            let why = result.failed.first?.reason ?? "it is still there"
            return (1, lines + ["Refused: \(wt.path) — \(why); its worktree entry was left alone"], [])
        }
        lines.append("Moved to Trash: \(wt.path) (\(ByteCountFormatter.string(fromByteCount: stats.size, countStyle: .file)))")
        var status: Int32 = 0
        do {
            // The same entry that was verified: still a real folder at the same canonical place.
            guard !LeftoverVerifier.isSymlink(admin), LeftoverVerifier.isDirectory(admin),
                  AgentLeftoverDetector.canonical(admin).path == admin.path else {
                throw Refusal("it changed after it was checked, so it was left alone")
            }
            _ = try remover.trashMover(admin)
            lines.append("Moved its worktree entry to Trash: \(admin.path)")
        } catch {
            status = 1
            lines.append("Warning: its worktree entry \(admin.path) could not be moved to the Trash "
                         + "(\(error)); git will list the worktree as missing")
        }

        var recovery = "Put the folder back from the Trash, or recreate it: git -C \(shellQuote(main.path)) worktree add "
            + "\(shellQuote(wt.path)) \(shellQuote(restore))"
        if let saved { recovery += saved.applyText }
        recovery += ". Kept branches live only in \(main.path); deleting that clone loses unpushed commits."
        var reason = c.reason
        if item.unpushedCommits > 0 {
            reason += " · \(item.unpushedCommits) commits not on GitHub, branch kept: \(kept ?? restore)"
        }
        let entries = HistoryDescriber.entries(for: result, owner: { _ in c.owner }, reason: { _ in reason },
                                               recovery: { _ in recovery }, removedBy: "agent", brief: c.brief, now: c.now)
        record(entries, &lines)
        return (status, lines, entries)
    }

    private func removeClone(_ item: AgentLeftover, save: Bool, _ c: Context) -> Outcome {
        if let problem = item.gitProblem { return refuse(item.url, Self.unknownFacts(problem)) }
        var risks: [String] = []
        if item.unpushedCommits > 0 { risks.append("\(item.unpushedCommits) commits not on any remote") }
        if item.hasStash { risks.append("stashed changes") }
        if !item.dirtyFiles.isEmpty { risks.append(Self.dirtyText(item.dirtyFiles)) }
        guard !risks.isEmpty else { return trash(item, recovery: HistoryDescriber.putBack, c) }
        guard save else {
            return refuse(item.url, "it has \(risks.joined(separator: ", ")); ask the user, then pass --save-changes "
                                    + "to bundle it before removing")
        }
        let saved: Saved
        do {
            saved = try saveWork(of: item.url, name: item.url.lastPathComponent, bundle: true,
                                 changes: !item.dirtyFiles.isEmpty, now: c.now)
        } catch {
            return refuse(item.url, "it could not be saved (\(error)); nothing was removed")
        }
        let bundle = saved.folder.appendingPathComponent("repo.bundle")
        var recovery = "Put it back from the Trash, or: git clone \(shellQuote(bundle.path))" + saved.applyText
        var line = "Saved all its branches and tags in \(bundle.path)"
        let stashes = saved.stashes
        if stashes > 0 {
            let refs = stashes == 1 ? "its stash as \(Self.stashRefs)0" : "its \(stashes) stashes as \(Self.stashRefs)0 to \(stashes - 1)"
            line += ", with \(refs)"
            recovery += "; to get the stashes back: git fetch \(shellQuote(bundle.path)) "
                + "'\(Self.stashRefs)*:\(Self.stashRefs)*', then git stash apply \(Self.stashRefs)0"
        }
        return trash(item, recovery: recovery, c, lines: [line])
    }

    static let stashRefs = "refs/aftersweep/stash/"

    /// `git bundle --all` carries only the newest stash (`refs/stash`); the older ones are reflog entries. Each
    /// stash of `dir` gets its own new ref `refs/aftersweep/stash/<n>` in `work` (a mirror of `dir`), so the bundle
    /// made from `work` carries all of them. Refs are only ever added: an existing ref with another value stops it.
    private func keepStashes(of dir: URL, in work: URL) throws -> Int {
        let l = git.run(["stash", "list", "--format=%H"], in: dir)
        guard l.status == 0 else { throw Refusal("git stash list: \(Self.firstLine(l.err))") }
        let shas = l.out.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        for (n, sha) in shas.enumerated() {
            guard sha.range(of: "^[0-9a-f]{40,64}$", options: .regularExpression) != nil else {
                throw Refusal("unexpected stash id from git: \(sha)")
            }
            let ref = "\(Self.stashRefs)\(n)"
            let existing = git.run(["--git-dir=\(work.path)", "rev-parse", "--verify", "--quiet", ref], in: work)
            if existing.status == 0 {
                guard existing.out.trimmingCharacters(in: .whitespacesAndNewlines) == sha else {
                    throw Refusal("\(ref) already exists")
                }
                continue
            }
            // The empty old value makes git refuse unless the ref is new.
            let u = git.run(["--git-dir=\(work.path)", "update-ref", "--no-deref", ref, sha, ""], in: work)
            guard u.status == 0 else { throw Refusal("git update-ref: \(Self.firstLine(u.err))") }
        }
        return shas.count
    }

    /// Moves a verified item to the Trash through the remover (and so through the policy) and records it.
    private func trash(_ item: AgentLeftover, recovery: String, _ c: Context, lines: [String] = []) -> Outcome {
        let stats = FileMeasure.stats(of: item.url)
        let found = FoundItem(url: item.url, size: stats.size, lastModified: stats.lastModified, kind: "Agent leftover",
                              preselected: true, requiresAdmin: !FileManager.default.isWritableFile(atPath: item.url.path))
        let result = remover.moveToTrash([found])
        var lines = lines
        for r in result.removed {
            lines.append("Moved to Trash: \(r.url.path) (\(ByteCountFormatter.string(fromByteCount: r.size, countStyle: .file)))")
        }
        for f in result.failed { lines.append("Refused: \(f.item.url.path) — \(f.reason)") }
        let entries = HistoryDescriber.entries(for: result, owner: { _ in c.owner }, reason: { _ in c.reason },
                                               recovery: { _ in recovery }, removedBy: "agent", brief: c.brief, now: c.now)
        record(entries, &lines)
        return (result.failed.isEmpty && !result.removed.isEmpty ? 0 : 1, lines, entries)
    }

    private func record(_ entries: [HistoryEntry], _ lines: inout [String]) {
        guard !entries.isEmpty else { return }
        let history = CleanupHistory(folder: layout.historyFolder)
        do {
            try history.append(entries)
            lines.append("Recorded in \(history.markdownURL.path)")
        } catch {
            lines.append("Warning: could not write the history: \(error.localizedDescription)")
        }
    }

    // MARK: Worktree entry (R12)

    /// The worktree's own entry (`<main>/.git/worktrees/<id>`), trusted only if git in the worktree names it, it
    /// really is a direct child of the main checkout's `worktrees` folder, the main checkout lists the worktree, and
    /// the entry's `gitdir` points back at this worktree. The worktree's `.git` file alone is never trusted: the
    /// agent can edit it to point at another worktree's entry or anywhere else.
    func trustedAdminEntry(worktree wt: URL, main: URL) throws -> (admin: URL, locked: Bool) {
        func trimmed(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines) }
        let gd = git.run(["rev-parse", "--git-dir"], in: wt)
        guard gd.status == 0, !trimmed(gd.out).isEmpty else { throw Refusal("git could not read it") }
        let admin = AgentLeftoverDetector.canonical(Self.resolve(trimmed(gd.out), against: wt))
        let cd = git.run(["rev-parse", "--git-common-dir"], in: main)
        guard cd.status == 0, !trimmed(cd.out).isEmpty else { throw Refusal("git could not read \(main.path)") }
        let common = AgentLeftoverDetector.canonical(Self.resolve(trimmed(cd.out), against: main))
        let entries = common.appendingPathComponent("worktrees").path
        guard admin.deletingLastPathComponent().path == entries, !LeftoverVerifier.isSymlink(admin),
              LeftoverVerifier.isDirectory(admin) else {
            throw Refusal("its .git file points outside \(entries)")
        }
        let list = git.run(["worktree", "list", "--porcelain"], in: main)
        let block = list.out.components(separatedBy: "\n\n").map { $0.split(separator: "\n") }.first { lines in
            lines.first.map { $0.hasPrefix("worktree ")
                && AgentLeftoverDetector.canonical(URL(fileURLWithPath: String($0.dropFirst(9)))).path == wt.path } ?? false
        }
        guard list.status == 0, let block else { throw Refusal("\(main.path) does not list it") }
        guard let back = try? String(contentsOf: admin.appendingPathComponent("gitdir"), encoding: .utf8),
              AgentLeftoverDetector.canonical(Self.resolve(trimmed(back), against: admin)).path
                == AgentLeftoverDetector.canonical(wt.appendingPathComponent(".git")).path else {
            throw Refusal("\(admin.lastPathComponent) belongs to another worktree")
        }
        return (admin, block.contains { $0 == "locked" || $0.hasPrefix("locked ") })
    }

    private static func resolve(_ path: String, against base: URL) -> URL {
        path.hasPrefix("/") ? URL(fileURLWithPath: path) : base.appendingPathComponent(path)
    }

    // MARK: Kept branch

    /// Creates `aftersweep/kept/<name>` (or `-2`, `-3`, …) at `sha`. `git branch` refuses to overwrite, so an
    /// existing ref is never moved.
    func createKeptBranch(for folderName: String, at sha: String, in main: URL) throws -> String {
        let base = "aftersweep/kept/" + Self.refSafe(folderName)
        for n in 1...50 {
            let name = n == 1 ? base : "\(base)-\(n)"
            guard git.run(["check-ref-format", "refs/heads/\(name)"], in: main).status == 0 else {
                throw Refusal("\(name) is not a valid branch name")
            }
            if git.run(["show-ref", "--verify", "--quiet", "refs/heads/\(name)"], in: main).status == 0 { continue }
            if git.run(["branch", "--no-track", name, sha], in: main).status == 0 { return name }
        }
        throw Refusal("no free name under \(base)")
    }

    /// A folder name made safe for a branch name (spaces and git's special characters become `-`).
    static func refSafe(_ name: String) -> String {
        var out = ""
        for ch in name.unicodeScalars {
            out.unicodeScalars.append(ch.value < 0x20 || ch.value == 0x7F || " ~^:?*[\\".unicodeScalars.contains(ch) ? "-" : ch)
        }
        while out.contains("..") { out = out.replacingOccurrences(of: "..", with: ".") }
        out = out.replacingOccurrences(of: "@{", with: "-{")
        if out.hasSuffix(".lock") { out = String(out.dropLast(5)) }
        out = out.trimmingCharacters(in: CharacterSet(charactersIn: ".-"))
        return out.isEmpty || out == "@" ? "worktree" : out
    }

    // MARK: Saving

    private struct Saved {
        let folder: URL
        let staged: Bool
        let unstaged: Bool
        let untracked: Int
        var stashes = 0
        /// The history's ", then apply …" clause, run inside the restored folder (empty when only a bundle was
        /// written). The staged patch goes first, into the index too; the unstaged one applies on top of it.
        var applyText: String {
            var steps: [String] = []
            if staged { steps.append("git apply --index \(shellQuote(folder.appendingPathComponent("staged.patch").path))") }
            if unstaged { steps.append("git apply \(shellQuote(folder.appendingPathComponent("unstaged.patch").path))") }
            var text = ""
            if !steps.isEmpty {
                text = ", then apply the saved changes inside it" + (steps.count > 1 ? ", in this order: " : ": ")
                    + steps.joined(separator: ", then ")
            }
            if untracked > 0 { text += (text.isEmpty ? ", then" : ", and") + " copy back \(folder.path)/untracked/" }
            return text
        }
    }

    /// Writes `saved/<stamp>-<name>/` under the history folder: `repo.bundle` (`bundle`), and (`changes`) the staged
    /// changes as `staged.patch`, the unstaged ones as `unstaged.patch` (each only when not empty) and copies of the
    /// new non-ignored files under `untracked/`.
    private func saveWork(of dir: URL, name: String, bundle: Bool, changes: Bool, now: Date) throws -> Saved {
        let fm = FileManager.default
        let stamp: String = {
            let f = DateFormatter()
            f.locale = Locale(identifier: "en_US_POSIX")
            f.dateFormat = "yyyy-MM-dd-HHmmss"
            return f.string(from: now)
        }()
        let root = layout.historyFolder.appendingPathComponent("saved")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        // A real folder right under the history folder, never a symlink and never inside what is being removed.
        let history = AgentLeftoverDetector.canonical(layout.historyFolder).path
        let realRoot = AgentLeftoverDetector.canonical(root).path, item = AgentLeftoverDetector.canonical(dir).path
        guard !LeftoverVerifier.isSymlink(root), LeftoverVerifier.isDirectory(root), realRoot == history + "/saved",
              realRoot != item, !realRoot.hasPrefix(item + "/") else {
            throw Refusal("\(root.path) is not a plain folder in Aftersweep's history folder")
        }
        var folder = root.appendingPathComponent("\(stamp)-\(name)")
        var n = 2
        while fm.fileExists(atPath: folder.path) || LeftoverVerifier.isSymlink(folder) {
            folder = root.appendingPathComponent("\(stamp)-\(name)-\(n)"); n += 1
        }
        try fm.createDirectory(at: folder, withIntermediateDirectories: false)

        var stashes = 0
        if bundle {
            // Bundled from a mirror that borrows the clone's objects, so the stash refs are added there and the
            // clone itself is never written to (a write would also make it look changed just now). The mirror holds
            // only refs Aftersweep made a moment ago; it is removed once the bundle is written.
            let file = folder.appendingPathComponent("repo.bundle")
            let work = folder.appendingPathComponent("bundle-work.git")
            defer { try? fm.removeItem(at: work) }
            let m = git.run(["clone", "-q", "--mirror", "--shared", "--", dir.path, work.path], in: folder)
            guard m.status == 0 else { throw Refusal("git clone --mirror: \(Self.firstLine(m.err))") }
            stashes = try keepStashes(of: dir, in: work)
            let b = git.run(["--git-dir=\(work.path)", "bundle", "create", file.path, "--all"], in: work)
            guard b.status == 0, fm.fileExists(atPath: file.path) else { throw Refusal("git bundle: \(Self.firstLine(b.err))") }
        }
        var copied = 0, staged = false, unstaged = false
        if changes {
            // Two patches, as one HEAD-to-disk patch loses a staged version that differs from both HEAD and the file
            // on disk: the index against HEAD (applied with `git apply --index`), then the files against the index.
            // Plumbing `diff-index`/`diff-files`, not `diff`: porcelain diff rewrites the index to refresh stale stat
            // data (even with --no-optional-locks), which would make a task clone look changed just now.
            staged = try writePatch(["diff-index", "--cached", "-p", "--binary", "HEAD"],
                                    to: folder.appendingPathComponent("staged.patch"), from: dir)
            unstaged = try writePatch(["diff-files", "-p", "--binary"],
                                      to: folder.appendingPathComponent("unstaged.patch"), from: dir)
            copied = try copyUntracked(from: dir, to: folder.appendingPathComponent("untracked"))
        }
        return Saved(folder: folder, staged: staged, unstaged: unstaged, untracked: copied, stashes: stashes)
    }

    /// Runs a git diff plumbing command into `file`, written by git itself (no text decoding), with no textconv,
    /// external diff, colour, renames or custom prefixes. False (and no file) when there is nothing to apply, since
    /// `git apply` refuses an empty patch.
    private func writePatch(_ command: [String], to file: URL, from dir: URL) throws -> Bool {
        let fm = FileManager.default
        let d = git.run(command + ["--no-textconv", "--no-ext-diff", "--no-color", "--no-renames", "--no-relative",
                                   "--src-prefix=a/", "--dst-prefix=b/", "--output=\(file.path)"], in: dir)
        guard d.status == 0, let size = (try? fm.attributesOfItem(atPath: file.path))?[.size] as? NSNumber else {
            throw Refusal("git \(command[0]): \(Self.firstLine(d.err))")
        }
        if size.intValue > 0 { return true }
        try fm.removeItem(at: file)
        return false
    }

    /// Copies exactly the files `GitRunner.untrackedFiles` names: the same rule that made the leftover dirty.
    /// Symlinks are copied as symlinks and never followed, and nothing reached through a symlinked folder is copied.
    private func copyUntracked(from dir: URL, to dest: URL) throws -> Int {
        let fm = FileManager.default
        let r = git.run(GitRunner.untrackedFiles, in: dir)
        guard r.status == 0 else { throw Refusal("git ls-files: \(Self.firstLine(r.err))") }
        let root = AgentLeftoverDetector.canonical(dir).path
        var count = 0
        for entry in r.out.split(separator: "\0").map(String.init) where !entry.isEmpty {
            let rel = entry.hasSuffix("/") ? String(entry.dropLast()) : entry   // an untracked nested repository
            let parts = rel.split(separator: "/")
            guard !rel.hasPrefix("/"), !parts.isEmpty, !parts.contains(where: { $0 == ".." || $0 == "." }) else {
                throw Refusal("unexpected path from git: \(entry)")
            }
            let src = dir.appendingPathComponent(rel)
            let parent = AgentLeftoverDetector.canonical(src.deletingLastPathComponent()).path
            guard parent == root || parent.hasPrefix(root + "/") else { throw Refusal("\(rel) is reached through a symlink") }
            let dst = dest.appendingPathComponent(rel)
            try fm.createDirectory(at: dst.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Self.copyKeepingLinks(src, to: dst)
            count += 1
        }
        return count
    }

    private static func copyKeepingLinks(_ src: URL, to dst: URL) throws {
        let fm = FileManager.default
        switch try fm.attributesOfItem(atPath: src.path)[.type] as? FileAttributeType {   // lstat: links not followed
        case .typeSymbolicLink?:
            try fm.createSymbolicLink(atPath: dst.path, withDestinationPath: fm.destinationOfSymbolicLink(atPath: src.path))
        case .typeDirectory?:
            try fm.createDirectory(at: dst, withIntermediateDirectories: true)
            for child in try fm.contentsOfDirectory(atPath: src.path) {
                try copyKeepingLinks(src.appendingPathComponent(child), to: dst.appendingPathComponent(child))
            }
        case .typeRegular?:
            try fm.copyItem(at: src, to: dst)
        default:
            break   // sockets, pipes, devices: nothing to save
        }
    }

    private static func firstLine(_ s: String) -> String {
        s.split(separator: "\n").first.map(String.init) ?? "failed"
    }

    // MARK: Text

    static func describe(_ kind: AgentLeftover.Kind) -> String {
        switch kind {
        case .worktree: "a linked git worktree"
        case .orphanWorktree: "a worktree folder git no longer lists"
        case .taskFolder: "an agent task folder"
        case .taskClone: "an agent task folder that is a git clone"
        case .regenerable: "ignored build output"
        }
    }

    /// `<project name> · <agent>`: the `--owner` the agent gave, else the agent its markers name. (The helper's items
    /// come from the detector, which never looks up authors.)
    static func ownerText(_ item: AgentLeftover, _ given: String?) -> String {
        let project = item.project?.lastPathComponent ?? "Home folder"
        let who: String
        if let g = given?.trimmingCharacters(in: .whitespacesAndNewlines), !g.isEmpty {
            who = g
        } else if let tag = [(AgentKindTag.codex, "Codex"), (.claude, "Claude Code"), (.bb, "bb")]
                    .first(where: { item.markers.contains($0.0) }) {
            who = tag.1
        } else {
            who = "unknown author"
        }
        return "\(project) · \(who)"
    }
}

struct Refusal: Error, CustomStringConvertible {
    let description: String
    init(_ why: String) { description = why }
}

/// Decides whether a path is an agent leftover Aftersweep may remove. Shared by `LeftoverRemoval` and the policy.
/// `@unchecked Sendable`: the detector's only closure lists process folders (lsof, or a test's fixed list).
struct LeftoverVerifier: @unchecked Sendable {
    enum Verdict { case accepted(AgentLeftover), refused(String), notLeftover }

    let detector: AgentLeftoverDetector
    let git: GitRunner

    static func isSymlink(_ url: URL) -> Bool {
        (try? FileManager.default.destinationOfSymbolicLink(atPath: url.path)) != nil
    }

    static func isDirectory(_ url: URL) -> Bool {
        var d: ObjCBool = false
        return FileManager.default.fileExists(atPath: url.path, isDirectory: &d) && d.boolValue
    }

    func verdict(_ url: URL) -> Verdict {
        let raw = url.path
        guard raw.hasPrefix("/"), !raw.split(separator: "/").contains(where: { $0 == ".." || $0 == "." }),
              !Self.isSymlink(url) else { return .notLeftover }
        // A git without `--attr-source` fails every call: nothing it says (or doesn't) can be trusted.
        guard git.supportsAttrSource, detector.git.supportsAttrSource else {
            return .refused(AgentLeftoverDetector.gitTooOld)
        }
        if let item = detector.classify(url) {
            if item.inUse { return .refused("in use: it changed in the last 24 hours or a program is working in it") }
            if item.kind == .regenerable {
                let repo = item.url.deletingLastPathComponent()
                if let why = trackedFiles(item.url) ?? ignoreRuleProblem(item.url.lastPathComponent, in: repo, top: repo)
                    ?? Self.repositoryInside(item.url) {
                    return .refused(why)
                }
                return .accepted(item)
            }
            // Worktrees and clones refuse unknown facts themselves (with the R11 wording); an orphan or task folder
            // with unknown facts (git couldn't list worktrees, say) is refused here.
            if (item.kind == .orphanWorktree || item.kind == .taskFolder), let problem = item.gitProblem {
                return .refused("git facts could not be read (\(problem)); ask the user")
            }
            if let why = holdsMoreThanItself(item) { return .refused(why) }
            return .accepted(item)
        }
        return ignoredOutput(url) ?? .notLeftover
    }

    /// Why a worktree, orphan, task folder or clone must not go as one piece: it has submodules (whose git data
    /// lives elsewhere and whose changes `status` doesn't see), it is a clone other worktrees use, it is a place no
    /// leftover can be (the agent can forge worktree metadata for any folder), or it holds another repository.
    private func holdsMoreThanItself(_ item: AgentLeftover) -> String? {
        if item.kind == .worktree || item.kind == .taskClone {
            let fm = FileManager.default
            let gitmodules = item.url.appendingPathComponent(".gitmodules")
            if fm.fileExists(atPath: gitmodules.path) || Self.isSymlink(gitmodules) { return Self.submodules }
            let r = git.run(["ls-files", "-s", "-z"], in: item.url)
            guard r.status == 0 else { return "git could not list its files; ask the user" }
            if r.out.split(separator: "\0").contains(where: { $0.hasPrefix("160000 ") }) { return Self.submodules }
        }
        // A clone's own linked worktrees keep their git data inside it: trashing it would orphan them.
        if item.kind == .taskClone {
            let w = git.run(["worktree", "list", "--porcelain"], in: item.url)
            guard w.status == 0 else { return "git could not list its worktrees; ask the user" }
            if w.out.split(separator: "\n").filter({ $0.hasPrefix("worktree ") }).count > 1 {
                return "other worktrees use this clone; ask the user"
            }
        }
        // Only worktrees in an agent worktree folder of their own main checkout; the detector still lists others.
        if item.kind == .worktree || item.kind == .orphanWorktree {
            guard let main = item.project else { return "its main checkout is unknown; ask the user" }
            let m = AgentLeftoverDetector.canonical(main).path, p = AgentLeftoverDetector.canonical(item.url).path
            guard AgentLeftoverDetector.worktreeDirs.contains(where: { p.hasPrefix("\(m)/\($0)/") }) else {
                return "worktree outside an agent worktree folder; ask the user"
            }
        }
        do {
            if let nested = try Self.nestedRepository(in: item.url) {
                return "contains another git repository (\(nested)); ask the user"
            }
        } catch {
            return "\(error); ask the user"
        }
        if detector.isNeverALeftover(item.url) {
            return "it is the home folder, a standard home folder or a folder Aftersweep scans; never removed as a leftover"
        }
        return nil
    }

    static let submodules = "contains git submodules; ask the user"

    /// Why ignored build output is not just build output: it is (or holds) a git repository. `node_modules` itself is
    /// not searched, as packages installed from git may carry their own `.git`.
    static func repositoryInside(_ u: URL) -> String? {
        guard u.lastPathComponent != "node_modules" else { return nil }
        do {
            if let found = try nestedRepository(in: u, countingOwn: true) {
                return "contains a git repository (\(found)); ask the user"
            }
        } catch {
            return "\(error); ask the user"
        }
        return nil
    }

    /// The first `.git` below `root` other than its own top-level one, within 6 folder levels. `node_modules` is
    /// skipped (packages installed from git carry their own) and symlinked folders are never followed.
    static func nestedRepository(in root: URL, maxDepth: Int = 6, countingOwn: Bool = false) throws -> String? {
        let fm = FileManager.default
        var queue: [(url: URL, rel: String, depth: Int)] = [(root, "", 0)]
        while !queue.isEmpty {
            let (dir, rel, depth) = queue.removeFirst()
            guard let names = try? fm.contentsOfDirectory(atPath: dir.path) else {
                throw Refusal("\(rel.isEmpty ? "it" : rel) could not be read")
            }
            for name in names.sorted() {
                let childRel = rel.isEmpty ? name : "\(rel)/\(name)"
                if name.lowercased() == ".git" {
                    if depth > 0 || countingOwn { return childRel }
                    continue
                }
                if name == "node_modules" || depth + 1 > maxDepth { continue }
                let child = dir.appendingPathComponent(name)
                if (try? fm.attributesOfItem(atPath: child.path)[.type] as? FileAttributeType) == .typeDirectory {   // lstat
                    queue.append((child, childRel, depth + 1))
                }
            }
        }
        return nil
    }

    /// A regenerable folder (e.g. `node_modules`) that git ignores, nested in a leftover that is not in use or in an
    /// idle main checkout: the "ignored files" row of the worktree rule.
    private func ignoredOutput(_ url: URL) -> Verdict? {
        let name = url.lastPathComponent
        guard AgentLeftoverDetector.regenerableNames.contains(name), Self.isDirectory(url) else { return nil }
        let u = AgentLeftoverDetector.canonical(url)
        let parent = u.deletingLastPathComponent()
        let top = git.run(["rev-parse", "--show-toplevel"], in: parent)
        guard top.status == 0 else { return nil }
        let checkout = AgentLeftoverDetector.canonical(
            URL(fileURLWithPath: top.out.trimmingCharacters(in: .whitespacesAndNewlines)))
        guard checkout.path != u.path,
              git.run(["check-ignore", "-q", "--", name], in: parent).status == 0 else { return nil }
        if let why = trackedFiles(u) ?? ignoreRuleProblem(name, in: parent, top: checkout) ?? Self.repositoryInside(u) {
            return .refused(why)
        }
        if detector.isProtected(u) { return .refused("a project's own files name it as data; ask the user") }
        if let owner = detector.classify(checkout), owner.url.path == checkout.path {
            if owner.inUse { return .refused("in use: \(checkout.path) changed in the last 24 hours or a program is working in it") }
            // Its ignore rules (or other git facts) can't be trusted, e.g. the branch committed its own .gitignore.
            if let problem = owner.gitProblem { return .refused("git facts could not be read (\(problem)); ask the user") }
            return .accepted(AgentLeftover(url: u, size: 0, lastModified: nil, kind: .regenerable,
                                           project: owner.project, markers: owner.markers))
        }
        if detector.idleCheckout(containing: u)?.path == checkout.path {
            return .accepted(AgentLeftover(url: u, size: 0, lastModified: nil, kind: .regenerable, project: checkout))
        }
        return nil
    }

    /// Why git's ignoring `name` (in `dir`, inside the checkout `top`) does not make it build output, or nil when it
    /// does: the matching rule must come from a `.gitignore` that is committed and unchanged. `.git/info/exclude`,
    /// excludes files, and new or edited `.gitignore` files are all the agent's to write. The comparison hashes the
    /// file with `--no-filters`, so no filter can run.
    func ignoreRuleProblem(_ name: String, in dir: URL, top: URL) -> String? {
        let refused = "git ignores it only through rules that aren't a committed, unchanged .gitignore; ask the user"
        func trimmed(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines) }
        // -z: NUL-separated <source> <line> <pattern> <path>, nothing quoted.
        let r = git.run(["-c", "core.excludesFile=/dev/null", "check-ignore", "-v", "-z", "--stdin"], in: dir,
                        input: Data((name + "\0").utf8))
        let fields = r.out.split(separator: "\0", omittingEmptySubsequences: false).map(String.init)
        guard r.status == 0, fields.count >= 4, fields[3] == name else { return refused }
        let source = fields[0], line = fields[1], pattern = fields[2]
        guard AgentLeftoverDetector.isGitignorePath(source), !source.contains(":"),
              !source.hasPrefix("/"), !line.isEmpty, line.allSatisfy(\.isNumber), !pattern.hasPrefix("!"),
              !source.split(separator: "/").contains(where: { $0 == ".." || $0 == "." || $0 == ".git" }) else { return refused }
        guard git.run(["ls-files", "--error-unmatch", "--", source], in: top).status == 0 else { return refused }
        let have = git.run(["hash-object", "--no-filters", "--", source], in: top)
        let committed = git.run(["rev-parse", "--verify", "--quiet", "HEAD:\(source)"], in: top)
        guard have.status == 0, committed.status == 0, !trimmed(have.out).isEmpty,
              trimmed(have.out) == trimmed(committed.out) else { return refused }
        return nil
    }

    /// Why an ignored folder is still not just build output: git tracks files inside it (or can't tell).
    private func trackedFiles(_ u: URL) -> String? {
        let r = git.run(["ls-files", "-z", "--", u.lastPathComponent], in: u.deletingLastPathComponent())
        guard r.status == 0 else { return "git could not list its files; ask the user" }
        return r.out.isEmpty ? nil : "git tracks files inside it; it is not just build output"
    }
}
