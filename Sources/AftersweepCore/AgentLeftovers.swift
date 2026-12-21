import Foundation

public enum AgentKindTag: String, Sendable, Hashable { case codex, claude, bb }

public struct AgentLeftover: Identifiable, Hashable, Sendable {
    public enum Kind: String, Sendable { case worktree, orphanWorktree, taskFolder, taskClone, regenerable }

    public var id: String { url.path }
    public let url: URL
    public let size: Int64
    public let lastModified: Date?
    public let kind: Kind
    /// The main checkout this belongs to; nil for loose home folders.
    public let project: URL?
    public let branch: String?
    public let head: String?
    public let detached: Bool
    public let unpushedCommits: Int
    /// Non-ignored changed files, at most 20 names.
    public let dirtyFiles: [String]
    public let inUse: Bool
    public let markers: Set<AgentKindTag>
    public var author: LeftoverAuthor?
    /// Non-nil (short reason) when a git fact could not be read: unpushed/dirty/stash are then unknown, treat as unsafe.
    public var gitProblem: String?
    /// True when `git stash list` is non-empty (only computed for task clones).
    public var hasStash: Bool

    public init(url: URL, size: Int64, lastModified: Date?, kind: Kind, project: URL?, branch: String? = nil,
                head: String? = nil, detached: Bool = false, unpushedCommits: Int = 0, dirtyFiles: [String] = [],
                inUse: Bool = false, markers: Set<AgentKindTag> = [], author: LeftoverAuthor? = nil, gitProblem: String? = nil,
                hasStash: Bool = false) {
        self.url = url; self.size = size; self.lastModified = lastModified; self.kind = kind
        self.project = project; self.branch = branch; self.head = head; self.detached = detached
        self.unpushedCommits = unpushedCommits; self.dirtyFiles = dirtyFiles; self.inUse = inUse
        self.markers = markers; self.author = author; self.gitProblem = gitProblem; self.hasStash = hasStash
    }
}

public struct AgentLeftoverGroup: Identifiable, Sendable {
    public let title: String
    public let project: URL?
    public let items: [AgentLeftover]
    public var id: String { project?.path ?? "home-folder" }
    public var size: Int64 { items.reduce(0) { $0 + $1.size } }

    public init(title: String, project: URL?, items: [AgentLeftover]) {
        self.title = title; self.project = project; self.items = items
    }
}

/// An agent's own data, or project data named in a project's files, that Aftersweep shows for information only.
public struct ProtectedData: Hashable, Sendable {
    public let url: URL
    public let size: Int64
    public let namedIn: [String]

    public init(url: URL, size: Int64, namedIn: [String]) {
        self.url = url; self.size = size; self.namedIn = namedIn
    }
}

public struct AgentLeftoverScan: Sendable {
    public var groups: [AgentLeftoverGroup]
    public var protected: [ProtectedData]

    public init(groups: [AgentLeftoverGroup], protected: [ProtectedData] = []) {
        self.groups = groups; self.protected = protected
    }
}

/// Finds git worktrees, agent task folders and regenerable build output that agents left behind.
/// It only reads and measures; nothing here deletes anything.
public struct AgentLeftoverDetector {
    public let layout: Layout
    public let git: GitRunner
    public let now: Date
    /// nil: unknown (lsof failed or timed out), and then every candidate counts as in use.
    public let processDirectories: () -> [String]?

    public init(layout: Layout, git: GitRunner = GitRunner(), now: Date = Date(),
                processDirectories: @escaping () -> [String]? = AgentLeftoverDetector.liveProcessDirectories) {
        self.layout = layout; self.git = git; self.now = now; self.processDirectories = processDirectories
    }

    // MARK: Rules

    static let standardHomeFolders: Set<String> = ["Applications", "Desktop", "Documents", "Downloads", "Library",
                                                   "Movies", "Music", "Pictures", "Public"]
    static let historyFolders = [".codex", ".claude", ".gemini", ".cursor", ".opencode", ".local/share/opencode", ".bb"]
    static let regenerableNames: Set<String> = ["node_modules", "target", ".next", "dist", "build", ".venv"]
    static let worktreeDirs = [".worktrees", ".codex-worktrees", ".claude/worktrees"]
    static let taskIdleDays = 7.0, repoIdleDays = 30.0, inUseHours = 24.0

    private static let ticket = try! NSRegularExpression(pattern: "(?<![A-Za-z])[A-Za-z]{2,}\\d{1,5}(?!\\d)")
    private static let date = try! NSRegularExpression(pattern: "(?<!\\d)20(\\d{6}|\\d{2}-\\d{2}-\\d{2})(?!\\d)")

    static func matchesTaskName(_ name: String) -> Bool {
        let r = NSRange(name.startIndex..., in: name)
        return ticket.firstMatch(in: name, range: r) != nil && date.firstMatch(in: name, range: r) != nil
    }

    /// Working folder of every running process, or nil when lsof can't say (didn't start, failed, or took longer
    /// than `timeout`): unknown must never read as "no process works there".
    public static func liveProcessDirectories() -> [String]? {
        processDirectories(lsof: URL(fileURLWithPath: "/usr/sbin/lsof"), timeout: 30)
    }

    /// At most this many readings of one lsof name are tried (each `^` that may stand for a control character
    /// starts another); a name with more can't be read back, and the check is then unknown.
    static let maxLsofReadings = 64

    /// lsof's `n` lines, with its escapes read back. Every reading of every name is listed (a candidate is in use
    /// if any of them is in it); a name that can't be read back makes the whole answer unknown.
    static func processDirectories(lsof: URL, timeout: TimeInterval) -> [String]? {
        let p = Process()
        p.executableURL = lsof
        p.arguments = ["-a", "-d", "cwd", "-Fn"]
        // In other locales lsof prints bytes from 0x80 raw; in C it writes them as \xNN, read back below.
        var env = ProcessInfo.processInfo.environment
        env["LC_ALL"] = "C"
        p.environment = env
        let out = Pipe(), err = Pipe()
        p.standardOutput = out
        p.standardError = err
        p.standardInput = FileHandle.nullDevice
        let r = GitRunner.launch(p, out: out, err: err, timeout: timeout)
        guard !r.timedOut, r.status == 0 else { return nil }
        var dirs: [String] = [], seen: Set<[UInt8]> = []
        for line in r.out.split(separator: UInt8(ascii: "\n")) where line.first == UInt8(ascii: "n") && line.count > 1 {
            guard let readings = lsofReadings(Array(line.dropFirst())) else { return nil }
            for reading in readings where seen.insert(reading).inserted {
                dirs.append(String(decoding: reading, as: UTF8.self))
            }
        }
        return dirs.isEmpty ? nil : dirs   // lsof itself has a working folder: none listed means it didn't work
    }

    /// The names (raw bytes) one lsof name can stand for, as the CLI's `lsof_readings` reads them. With `LC_ALL=C`
    /// lsof prints `\\` for `\`; `\n`, `\t`, `\r`, `\b` and `\f` for those characters; `\xNN` for every other byte it
    /// won't print (0x7f, and from 0x80 but 0xff); `^@` to `^_` for the other control characters and `^?` for 0xff
    /// (`safepup` in lsof's `lib/misc.c`); but a literal `^` as itself. So `^c` is either that byte (decoding goes on
    /// after `c`) or a literal `^` (decoding goes on AT `c`, which may start an escape: `^\\` is `^` and `\`).
    /// Every reading is followed to the end; one that meets an escape lsof doesn't write (or one cut off at the end)
    /// is not a reading. nil when no reading is left, or there would be more than `maxLsofReadings`.
    static func lsofReadings(_ text: [UInt8]) -> [[UInt8]]? {
        let backslash = UInt8(ascii: "\\"), caret = UInt8(ascii: "^"), question = UInt8(ascii: "?")
        let named: [UInt8: UInt8] = [backslash: backslash, UInt8(ascii: "n"): 0x0a, UInt8(ascii: "t"): 0x09,
                                     UInt8(ascii: "r"): 0x0d, UInt8(ascii: "b"): 0x08, UInt8(ascii: "f"): 0x0c]
        func hex(_ c: UInt8) -> UInt8? {
            switch c {
            case UInt8(ascii: "0")...UInt8(ascii: "9"): return c - UInt8(ascii: "0")
            case UInt8(ascii: "a")...UInt8(ascii: "f"): return c - UInt8(ascii: "a") + 10
            case UInt8(ascii: "A")...UInt8(ascii: "F"): return c - UInt8(ascii: "A") + 10
            default: return nil
            }
        }
        var readings: [[UInt8]] = []
        var started = 1
        var pending: [(Int, [UInt8])] = [(0, [])]
        reading: while let (start, prefix) = pending.popLast() {
            var i = start, bytes = prefix
            while i < text.count {
                let c = text[i]
                if c == backslash {
                    guard i + 1 < text.count else { continue reading }   // cut off: not a reading
                    if let byte = named[text[i + 1]] {
                        bytes.append(byte); i += 2
                    } else if text[i + 1] == UInt8(ascii: "x"), i + 3 < text.count, let hi = hex(text[i + 2]),
                              let lo = hex(text[i + 3]) {
                        bytes.append(hi << 4 | lo); i += 4
                    } else {
                        continue reading   // lsof never writes this: not a reading
                    }
                } else if c == caret, i + 1 < text.count,
                          (UInt8(ascii: "@")...UInt8(ascii: "_")).contains(text[i + 1]) || text[i + 1] == question {
                    started += 1
                    if started > maxLsofReadings { return nil }
                    let n = text[i + 1]
                    pending.append((i + 2, bytes + [n == question ? 0xff : n - 0x40]))   // the control reading
                    bytes.append(caret); i += 1                                          // the literal one, at c
                } else {
                    bytes.append(c); i += 1
                }
            }
            readings.append(bytes)
        }
        return readings.isEmpty ? nil : readings
    }

    // MARK: Paths

    private var fm: FileManager { .default }
    private var home: URL { Self.canonical(layout.home) }

    static func canonical(_ url: URL) -> URL {
        // realpath, not resolvingSymlinksInPath(), which strips the /private prefix git and the file system report.
        let path = url.standardizedFileURL.path
        guard let resolved = realpath(path, nil) else { return URL(fileURLWithPath: path) }
        defer { free(resolved) }
        return URL(fileURLWithPath: String(cString: resolved))
    }

    private func isSymlink(_ url: URL) -> Bool {
        (try? url.resourceValues(forKeys: [.isSymbolicLinkKey]))?.isSymbolicLink == true
    }

    private func exists(_ url: URL) -> (exists: Bool, dir: Bool) {
        var d: ObjCBool = false
        let e = fm.fileExists(atPath: url.path, isDirectory: &d)
        return (e, d.boolValue)
    }

    private func isInsideHistory(_ path: String) -> Bool {
        let h = home.path
        return Self.historyFolders.contains { path == "\(h)/\($0)" || path.hasPrefix("\(h)/\($0)/") }
    }

    private func visibleChildren(_ url: URL) -> [URL] {
        ((try? fm.contentsOfDirectory(at: url, includingPropertiesForKeys: nil, options: [.skipsHiddenFiles])) ?? [])
            .filter { exists($0).dir && !isSymlink($0) }
            .map { URL(fileURLWithPath: $0.path) }
            .sorted { $0.path < $1.path }
    }

    /// A main checkout has a `.git` folder; a linked worktree has a `.git` file.
    private func hasGitDirectory(_ url: URL) -> Bool { exists(url.appendingPathComponent(".git")).dir }
    private func hasGitFile(_ url: URL) -> Bool {
        let e = exists(url.appendingPathComponent(".git")); return e.exists && !e.dir
    }

    /// Main checkouts within two levels of `folder`.
    private func repos(under folder: URL, skipping skip: Set<String> = []) -> [URL] {
        var found: [URL] = []
        for child in visibleChildren(folder) where !skip.contains(child.lastPathComponent) {
            if hasGitDirectory(child) { found.append(child); continue }
            for grand in visibleChildren(child) where hasGitDirectory(grand) { found.append(grand) }
        }
        return found
    }

    private func bbMarkers(_ url: URL) -> Bool {
        ((try? fm.contentsOfDirectory(atPath: url.path)) ?? [])
            .contains { $0.hasPrefix(".bb-env-") && $0.hasSuffix(".sh") }
    }

    // MARK: Scan roots

    /// The home folder, plus each top-level home folder that holds a git repository within two levels.
    /// Repos, task-named folders and folders carrying agent markers are never roots.
    public func scanRoots() -> [URL] {
        var roots = [home]
        for child in visibleChildren(home) where !Self.standardHomeFolders.contains(child.lastPathComponent) {
            if hasGitDirectory(child) || isTaskFolder(child) { continue }
            if !repos(under: child).isEmpty { roots.append(child) }
        }
        return roots
    }

    /// Everything one scan or batch of classifications needs, computed once.
    private final class Context {
        let roots: [URL]
        let repos: [URL]
        let processes: [String]?
        let measureSize: Bool
        var worktreeCache: [String: [Worktree]] = [:]
        var worktreeFailed: Set<String> = []
        /// False when git can't be run safely here (no `--attr-source`): every item's git facts are unknown.
        let gitOK: Bool
        var idleCache: [String: Date?] = [:]
        let projectGuard: ProjectDataGuard
        /// Paths the repositories' own files name, built once per context.
        let protectedTable: ProjectDataGuard.Table
        init(roots: [URL], repos: [URL], processes: [String]?, measureSize: Bool,
             projectGuard: ProjectDataGuard, protectedTable: ProjectDataGuard.Table, gitOK: Bool) {
            self.roots = roots; self.repos = repos; self.processes = processes; self.measureSize = measureSize
            self.projectGuard = projectGuard; self.protectedTable = protectedTable; self.gitOK = gitOK
        }
    }

    private func makeContext(measureSize: Bool) -> Context {
        let roots = scanRoots()
        var repoList: [URL] = [], seen = Set<String>()
        for root in roots {
            for r in repos(under: root, skipping: root == home ? Self.standardHomeFolders : []) where seen.insert(r.path).inserted {
                repoList.append(r)
            }
        }
        let projectGuard = ProjectDataGuard(home: home)
        return Context(roots: roots, repos: repoList, processes: processDirectories(), measureSize: measureSize,
                       projectGuard: projectGuard, protectedTable: projectGuard.protectedPaths(projects: repoList),
                       gitOK: git.supportsAttrSource)
    }

    // MARK: Scan

    public func scan() -> AgentLeftoverScan {
        let ctx = makeContext(measureSize: true)
        var paths: [URL] = [], seen = Set<String>()
        func add(_ u: URL) { if seen.insert(u.path).inserted { paths.append(u) } }

        for repo in ctx.repos {
            for wt in (worktrees(of: repo, ctx) ?? []).dropFirst() { add(wt.url) }
            for d in Self.worktreeDirs { visibleChildren(repo.appendingPathComponent(d)).forEach(add) }
            for name in Self.regenerableNames.sorted() { add(repo.appendingPathComponent(name)) }
        }
        for root in ctx.roots {
            for child in visibleChildren(root) where root != home || !Self.standardHomeFolders.contains(child.lastPathComponent) {
                add(child)
            }
        }

        var byProject: [String: (URL?, [AgentLeftover])] = [:]
        var protectedItems: [ProtectedData] = []
        for p in paths {
            guard let item = classify(p, ctx) else { continue }
            if let files = ctx.projectGuard.namedIn(item.url, in: ctx.protectedTable, project: item.project) {
                protectedItems.append(ProtectedData(url: item.url, size: item.size, namedIn: files))
                continue
            }
            let key = item.project?.path ?? ""
            byProject[key, default: (item.project, [])].1.append(item)
        }
        let groups = byProject.values.map { project, items in
            AgentLeftoverGroup(title: project?.lastPathComponent ?? "Home folder", project: project,
                               items: items.sorted { $0.size > $1.size })
        }
        return AgentLeftoverScan(groups: groups.sorted { $0.size > $1.size },
                                 protected: protectedItems.sorted { $0.size > $1.size })
    }

    /// The leftover at `url`, if and only if `scan()` would list it. In-use items are returned with `inUse == true`.
    /// Cheap: it does not measure size (`size` is 0). Use `classify(_ urls:)` to check several paths with one
    /// discovery pass and one `lsof`.
    public func classify(_ url: URL) -> AgentLeftover? {
        classify([url])[url]
    }

    /// Classifies many paths with one scan-root/repo discovery and one process listing. Paths that are not
    /// leftovers are absent from the result. Sizes are not measured (0).
    public func classify(_ urls: [URL]) -> [URL: AgentLeftover] {
        let ctx = makeContext(measureSize: false)
        var result: [URL: AgentLeftover] = [:]
        for url in urls where !isSymlink(url) {
            guard let item = classify(Self.canonical(url), ctx),
                  !ctx.projectGuard.isProtected(item.url, in: ctx.protectedTable, project: item.project) else { continue }
            result[url] = item
        }
        return result
    }

    /// The main checkout under the scan roots that strictly contains `url` and has not changed for 30 days (the
    /// regenerable-output rule), or nil. Also nil when `url` is protected project data or a process works inside it.
    public func idleCheckout(containing url: URL) -> URL? {
        let ctx = makeContext(measureSize: false)
        let u = Self.canonical(url)
        guard !ctx.projectGuard.isProtected(u, in: ctx.protectedTable), !inUse(u.path, ctx),
              let repo = ctx.repos.filter({ u.path.hasPrefix($0.path + "/") }).max(by: { $0.path.count < $1.path.count }),
              repoIdleSince(repo, ctx).map({ $0 <= now.addingTimeInterval(-Self.repoIdleDays * 86_400) }) == true
        else { return nil }
        return repo
    }

    /// True when a repository's own files name `url` (or something inside it, or a folder holding it) as data.
    /// Uses the same project as the listing (`classify`'s `project`), so the two always agree; a path that is not a
    /// candidate has no project and gets no exemption.
    public func isProtected(_ url: URL) -> Bool {
        let ctx = makeContext(measureSize: false)
        let u = Self.canonical(url)
        return ctx.projectGuard.isProtected(u, in: ctx.protectedTable, project: classify(u, ctx)?.project)
    }

    /// Folders that are never removed as agent leftovers whatever git says about them: the home folder, its standard
    /// folders (Desktop, Documents, …, Sites), and every scan root and its ancestors. Compared without case.
    public func isNeverALeftover(_ url: URL) -> Bool {
        let p = Self.canonical(url).path.lowercased()
        let h = home.path.lowercased()
        if p == h || h.hasPrefix(p + "/") || p == "/" { return true }
        let parent = (p as NSString).deletingLastPathComponent
        let never = Self.standardHomeFolders.union(["Sites"]).map { $0.lowercased() }
        if parent == h && never.contains((p as NSString).lastPathComponent) { return true }
        return scanRoots().contains { r in
            let root = Self.canonical(r).path.lowercased()
            return root == p || root.hasPrefix(p + "/")
        }
    }

    // MARK: Classification

    private struct Worktree { let url: URL; let head: String?; let branch: String?; let detached: Bool }

    /// nil when git could not list them (never read as "no worktrees").
    private func worktrees(of dir: URL, _ ctx: Context) -> [Worktree]? {
        if let cached = ctx.worktreeCache[dir.path] { return cached }
        if ctx.worktreeFailed.contains(dir.path) { return nil }
        guard let list = listWorktrees(of: dir) else { ctx.worktreeFailed.insert(dir.path); return nil }
        ctx.worktreeCache[dir.path] = list
        return list
    }

    private func listWorktrees(of dir: URL) -> [Worktree]? {
        let r = git.run(["worktree", "list", "--porcelain"], in: dir)
        guard r.status == 0 else { return nil }
        var result: [Worktree] = []
        for block in r.out.components(separatedBy: "\n\n") {
            var path: String?, head: String?, branch: String?, detached = false
            for line in block.split(separator: "\n") {
                if line.hasPrefix("worktree ") { path = String(line.dropFirst(9)) }
                else if line.hasPrefix("HEAD ") { head = String(line.dropFirst(5)) }
                else if line.hasPrefix("branch ") {
                    let ref = String(line.dropFirst(7))
                    branch = ref.hasPrefix("refs/heads/") ? String(ref.dropFirst(11)) : ref
                } else if line == "detached" { detached = true }
            }
            if let path { result.append(Worktree(url: Self.canonical(URL(fileURLWithPath: path)), head: head,
                                                 branch: branch, detached: detached)) }
        }
        return result
    }

    static let gitTooOld = "git too old to inspect safely"

    private func classify(_ url: URL, _ ctx: Context) -> AgentLeftover? {
        guard var item = classifyItem(url, ctx) else { return nil }
        if !ctx.gitOK { item.gitProblem = Self.gitTooOld }
        return item
    }

    private func classifyItem(_ url: URL, _ ctx: Context) -> AgentLeftover? {
        let path = url.path
        let e = exists(url)
        guard e.exists, e.dir, !isInsideHistory(path) else { return nil }
        let parentPath = Self.canonical(url.deletingLastPathComponent()).path

        // A folder whose `.git` is a file is a linked worktree, never a task folder: it is a candidate only when
        // its main checkout is under the scan roots (or it sits in a worktrees folder and git can't account for it).
        if hasGitFile(url) {
            let fromInside = listWorktrees(of: url)
            if let fromInside, let item = worktreeItem(url, fromInside, ctx) { return item }
            return orphanItem(url, gitWorksInside: fromInside != nil, ctx)
        }
        // Standalone checkout: never a candidate, unless it is an agent's task clone.
        if hasGitDirectory(url) {
            guard ctx.roots.contains(where: { $0.path == parentPath }), isTaskFolder(url) else { return nil }
            return taskItem(url, kind: .taskClone, ctx)
        }
        if let item = orphanItem(url, gitWorksInside: nil, ctx) { return item }
        if let repo = ctx.repos.first(where: { $0.path == parentPath }) {
            return regenerableItem(url, in: repo, ctx)
        }
        guard ctx.roots.contains(where: { $0.path == parentPath }),
              !(parentPath == home.path && Self.standardHomeFolders.contains(url.lastPathComponent)),
              !url.lastPathComponent.hasPrefix("."),
              isTaskFolder(url) else { return nil }
        return taskItem(url, kind: .taskFolder, ctx)
    }

    private func isTaskFolder(_ url: URL) -> Bool {
        Self.matchesTaskName(url.lastPathComponent) || bbMarkers(url)
    }

    private func inUse(_ path: String, _ ctx: Context) -> Bool {
        guard let processes = ctx.processes else { return true }   // unknown: never read as idle
        return processes.contains { $0 == path || $0.hasPrefix(path + "/") }
    }

    private func recentlyChanged(_ date: Date?) -> Bool {
        guard let date else { return false }
        return date > now.addingTimeInterval(-Self.inUseHours * 3600)
    }

    /// Newest modification time under `url`, without measuring sizes.
    private func newestModified(_ url: URL) -> Date? {
        var newest = (try? url.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
        if let en = fm.enumerator(at: url, includingPropertiesForKeys: [.contentModificationDateKey], options: []) {
            for case let u as URL in en {
                if let d = (try? u.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate,
                   newest.map({ d > $0 }) ?? true { newest = d }
            }
        }
        return newest
    }

    private func measure(_ url: URL, _ ctx: Context) -> (size: Int64, lastModified: Date?) {
        if ctx.measureSize { let s = FileMeasure.stats(of: url); return (s.size, s.lastModified) }
        return (0, newestModified(url))
    }

    private func markers(for url: URL, branch: String?) -> Set<AgentKindTag> {
        var m = Set<AgentKindTag>()
        let p = url.path
        if branch?.hasPrefix("codex/") == true || p.contains("/.codex-worktrees/") { m.insert(.codex) }
        if p.contains("/.claude/worktrees/") { m.insert(.claude) }
        if bbMarkers(url) { m.insert(.bb) }
        return m
    }

    private struct GitFacts { var unpushed = 0; var dirty: [String] = []; var stash = false; var problem: String? }

    /// Why `status` must not run here, or nil when the config is free of filter/textconv/command programs.
    /// Reading config executes nothing. Any include at all (`include.path`, `includeIf.*.path`) is refused, since
    /// its target can change between check and `status`, and `includeIf "onbranch:"` can make the shared
    /// `.git/config` mean something different in each worktree. So only the files themselves are listed, never
    /// with includes resolved. Nothing is cached.
    private func configBlock(_ url: URL) -> String? {
        func keys(_ out: String) -> [String] {
            out.split(separator: "\n").map { String($0.split(separator: "=", maxSplits: 1).first ?? "").lowercased() }
        }
        func dangerous(_ out: String) -> Bool {
            keys(out).contains { k in
                k.hasPrefix("filter.") || (k.hasPrefix("diff.") && (k.hasSuffix(".textconv") || k.hasSuffix(".command")))
            }
        }
        /// Other keys that name a program git may start: gpg (signature checks), pagers, ssh, askpass, credential
        /// helpers, editors and upload-pack hooks. `core.hooksPath` and `core.fsmonitor` are left alone: every call
        /// overrides them (`core.hooksPath=/dev/null`, `core.fsmonitor=false`), so husky and scalar repos still pass.
        func runsCommands(_ out: String) -> Bool {
            out.split(separator: "\n").contains { line in
                let parts = line.split(separator: "=", maxSplits: 1)
                let k = String(parts.first ?? "").lowercased()
                if k.hasPrefix("gpg.") && k.hasSuffix(".program") { return true }
                if ["log.showsignature", "core.pager", "core.sshcommand", "core.askpass", "core.editor",
                    "sequence.editor"].contains(k) { return true }
                if k.hasPrefix("pager.") || k.hasPrefix("credential.") || k.hasPrefix("uploadpack.") { return true }
                return false
            }
        }
        let unreadable = "repository config could not be read; not inspected"
        let filterMessage = "repository config defines filter commands; not inspected"
        let commandMessage = "repository config can run commands; not inspected"
        let timedOut = GitRunner.timedOutStatus
        // Includes first, listed by git itself without opening any (`--no-includes`): any include at all is refused
        // before anything resolves one. Exit 1 means no such key. An include git would block on (a FIFO, say)
        // blocks every git command that reads config; `GitRunner`'s timeout turns that into a failure here.
        let localIncludes = git.run(["config", "--no-includes", "--local", "--get-regexp", Self.includeKeys], in: url)
        switch localIncludes.status {
        case 0: return Self.usesIncludes
        case 1: break
        default: return unreadable
        }
        // `--worktree` fails when the repo has several worktrees and no worktree config: that just means none.
        let wtIncludes = git.run(["config", "--no-includes", "--worktree", "--get-regexp", Self.includeKeys], in: url)
        if wtIncludes.status == 0 { return Self.usesIncludes }
        if wtIncludes.status == timedOut { return unreadable }
        let local = git.run(["config", "--list", "--local", "--no-includes"], in: url)
        guard local.status == 0 else { return unreadable }
        if dangerous(local.out) { return filterMessage }
        if runsCommands(local.out) { return commandMessage }
        let wt = git.run(["config", "--list", "--worktree", "--no-includes"], in: url)   // failure just means none
        if wt.status == timedOut { return unreadable }
        if wt.status == 0, dangerous(wt.out) { return filterMessage }
        if wt.status == 0, runsCommands(wt.out) { return commandMessage }
        // `--attr-source` keeps `.gitattributes` out, but git always reads `info/attributes` in the git dirs.
        let dirs = git.run(["rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir"], in: url)
        let gitDirs = dirs.out.split(separator: "\n").map(String.init).filter { !$0.isEmpty }
        guard dirs.status == 0, gitDirs.count == 2 else { return unreadable }
        for d in gitDirs {
            let file = URL(fileURLWithPath: d).appendingPathComponent("info/attributes")
            if let attrs = try? fm.attributesOfItem(atPath: file.path),   // lstat: a symlink counts as present
               attrs[.type] as? FileAttributeType != .typeRegular || (attrs[.size] as? NSNumber)?.intValue ?? 1 > 0 {
                return "repository has info/attributes; not inspected"
            }
        }
        return nil
    }

    /// Reads what could be lost: unpushed commits, uncommitted files and (optionally) stashes.
    /// Any git failure is reported in `problem` rather than read as "clean".
    private func gitFacts(_ url: URL, allBranches: Bool, stash: Bool) -> GitFacts {
        var f = GitFacts()
        guard git.supportsAttrSource else { f.problem = Self.gitTooOld; return f }
        func note(_ what: String, _ err: String) {
            let reason = err.split(separator: "\n").first.map(String.init) ?? "exit status"
            if f.problem == nil { f.problem = "\(what) failed: \(reason)" }
        }
        let rev = git.run(["rev-list", "--count"] + (allBranches ? ["--all"] : ["HEAD"]) + ["--not", "--remotes"], in: url)
        if rev.status == 0, let n = Int(rev.out.trimmingCharacters(in: .whitespacesAndNewlines)) { f.unpushed = n }
        else { note("rev-list", rev.err) }
        // S18/S19: committed ignore rules are trusted only once a remote-tracking ref holds them. Any commit
        // reachable from HEAD but from no `refs/remotes/*` that touches a .gitignore counts, local main included
        // (an agent can commit there too); without a remote every commit counts (fails closed). `-m` diffs each
        // merge against every parent, so a merge that brings in or makes a .gitignore change counts too; `--root`
        // diffs a root commit (an orphan branch's first commit) too, whatever log.showRoot says. Only
        // names are listed: no content diff, no textconv.
        let log = git.run(["log", "--diff-merges=separate", "--root", "--format=", "--name-only", "-z", "--no-renames", "--no-ext-diff", "HEAD",
                           "--not", "--remotes"], in: url)
        if log.status != 0 { note("log", log.err) }
        else if log.out.split(whereSeparator: { $0 == "\0" || $0 == "\n" }).contains(where: { Self.isGitignorePath(String($0)) }) {
            f.problem = f.problem.map { "\($0); \(Self.branchChangedGitignore)" } ?? Self.branchChangedGitignore
        }
        if let block = configBlock(url) {
            // `status` (filters) and `stash list` (signature checks) could run the repo's commands: neither runs.
            f.problem = f.problem.map { "\($0); \(block)" } ?? block
            return f
        } else {
            dirtyFacts(url, &f)
        }
        if stash {
            let sl = git.run(["stash", "list"], in: url)
            if sl.status == 0 { f.stash = !sl.out.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
            else { note("stash list", sl.err) }
        }
        return f
    }

    /// True when the last component of a path git printed is `.gitignore` in any case or Unicode form: on a
    /// case-insensitive volume git reads `.GitIgnore` as ignore rules. A trailing `/` (a folder) is never one.
    static func isGitignorePath(_ path: String) -> Bool {
        guard !path.hasSuffix("/"), let last = path.split(separator: "/").last else { return false }
        return String(last).precomposedStringWithCanonicalMapping.lowercased() == ".gitignore"
    }

    /// Config keys that include other files: `include.path` and `includeIf.<condition>.path` (git lowercases
    /// section names before matching).
    static let includeKeys = "^(include|includeif)\\."
    static let usesIncludes = "repository config uses includes; not inspected"

    /// The `.gitignore` of `*` that Ruff, pytest and mypy write into their own cache folders, by folder name.
    static let toolCacheIgnores: [String: String] = [
        ".ruff_cache": "# Automatically created by ruff.\n*\n",
        ".pytest_cache": "# Created by pytest automatically.\n*\n",
        ".mypy_cache": "# Automatically created by mypy\n*\n",
    ]

    /// True only for a tool's own cache `.gitignore`: named exactly `.gitignore`, directly inside a folder named
    /// exactly as that tool names its cache, a regular file (not a link) whose text is exactly what the tool writes.
    /// It ignores only that cache folder, so it can't hide work elsewhere; anything else that ignores itself still
    /// makes the item "can't verify".
    static func isStandardToolCacheIgnore(_ path: String, in root: URL) -> Bool {
        let parts = path.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        guard parts.count >= 2, parts.last == ".gitignore", !parts.contains(where: { $0.isEmpty || $0 == "." || $0 == ".." }),
              let expected = toolCacheIgnores[parts[parts.count - 2]] else { return false }
        let file = root.appendingPathComponent(path)
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: file.path),
              attrs[.type] as? FileAttributeType == .typeRegular,
              let size = attrs[.size] as? NSNumber, size.intValue == expected.utf8.count,
              let data = FileManager.default.contents(atPath: file.path) else { return false }
        return data == Data(expected.utf8)
    }

    static let indexHidesChanges = "the index hides changes; ask the user"
    static let branchChangedGitignore = "this branch changed .gitignore; ask the user"
    static let ignoreRulesChanged = "a .gitignore was added or changed, or ignores itself, so it can hide new files; "
        + "ask the user"

    /// Fills `f.dirty` with every changed tracked file and every new file (`GitRunner.untrackedFiles`, the same rule
    /// `--save-changes` copies by), or sets `f.problem` when git could hide work from that list:
    /// - an assume-unchanged (lowercase `ls-files -v` tag) or skip-worktree (`S`) entry, which `status` and
    ///   `diff HEAD` both skip;
    /// - ignore rules that aren't the committed ones: a `.gitignore` that is new or edited (it can hide new files
    ///   that then aren't saved), or one git ignores (it hides itself and whatever it names), except the exact
    ///   cache `.gitignore` Ruff, pytest or mypy writes (`isStandardToolCacheIgnore`).
    /// `status` runs with `--untracked-files=all` (and `GitRunner`'s `status.showUntrackedFiles=all`,
    /// `core.excludesFile=/dev/null`); its new files are a subset of the `ls-files` list, which also ignores
    /// `info/exclude`.
    /// Known limit: `status` trusts the stat data stored in the index, so an index written by hand to pair the old
    /// blob with an edited file's current stat data hides a same-size edit. Repo settings can't do this; only a
    /// forged index file can.
    private func dirtyFacts(_ url: URL, _ f: inout GitFacts) {
        func fail(_ what: String, _ err: String) {
            let reason = err.split(separator: "\n").first.map(String.init) ?? "exit status"
            if f.problem == nil { f.problem = "\(what) failed: \(reason)" }
        }
        func entries(_ out: String) -> [String] { out.split(separator: "\0").map(String.init).filter { !$0.isEmpty } }
        let isGitignore = Self.isGitignorePath
        let st = git.run(["status", "--porcelain", "-z", "--untracked-files=all", "--no-renames",
                          "--ignore-submodules=all"], in: url)
        guard st.status == 0 else { return fail("status", st.err) }
        let others = git.run(GitRunner.untrackedFiles, in: url)
        guard others.status == 0 else { return fail("ls-files", others.err) }
        let index = git.run(["ls-files", "-v", "-z"], in: url)
        guard index.status == 0 else { return fail("ls-files", index.err) }
        let ignored = git.run(["ls-files", "--others", "--ignored", "--exclude-per-directory=.gitignore", "--directory",
                               "-z"], in: url)
        guard ignored.status == 0 else { return fail("ls-files", ignored.err) }

        // "XY path" each; a deleted .gitignore can't hide anything.
        let changed = entries(st.out).map { (code: String($0.prefix(2)), path: String($0.dropFirst(3))) }
        var dirty: [String] = [], seen = Set<String>()
        for p in changed.map(\.path) + entries(others.out) where seen.insert(p).inserted { dirty.append(p) }
        let hidden = entries(index.out).contains { e in
            guard let tag = e.first else { return false }
            return tag == "S" || tag.isLowercase
        }
        let rulesChanged = changed.contains { isGitignore($0.path) && $0.code.trimmingCharacters(in: .whitespaces) != "D"
                                                && $0.code != "DD" }
            || entries(others.out).contains(where: isGitignore)
            || entries(ignored.out).contains { isGitignore($0) && !Self.isStandardToolCacheIgnore($0, in: url) }
        if hidden { f.problem = f.problem.map { "\($0); \(Self.indexHidesChanges)" } ?? Self.indexHidesChanges }
        if rulesChanged { f.problem = f.problem.map { "\($0); \(Self.ignoreRulesChanged)" } ?? Self.ignoreRulesChanged }
        f.dirty = Array(dirty.prefix(20))
    }

    private func worktreeItem(_ url: URL, _ all: [Worktree], _ ctx: Context) -> AgentLeftover? {
        guard all.count > 1, let main = all.first,
              ctx.repos.contains(where: { $0.path == main.url.path }),
              let me = all.dropFirst().first(where: { $0.url.path == url.path }) else { return nil }
        if ctx.worktreeCache[main.url.path] == nil { ctx.worktreeCache[main.url.path] = all }
        let m = measure(url, ctx)
        let facts = gitFacts(url, allBranches: false, stash: false)
        return AgentLeftover(url: url, size: m.size, lastModified: m.lastModified, kind: .worktree,
                             project: main.url, branch: me.branch, head: me.head, detached: me.detached,
                             unpushedCommits: facts.unpushed, dirtyFiles: facts.dirty,
                             inUse: recentlyChanged(m.lastModified) || inUse(url.path, ctx),
                             markers: markers(for: url, branch: me.branch), gitProblem: facts.problem)
    }

    static let unverifiedWorktree = "worktree state could not be verified; ask the user"

    /// A folder inside a repo's worktree folders that git no longer lists. It is a verified orphan (no gitProblem)
    /// only when the containing repo's `worktree list` was read and doesn't list it, and `orphanProblem` finds nothing
    /// that ties it to a git admin entry. Otherwise its state is unknown and it carries a problem, so it is never removed.
    /// `gitWorksInside` is nil for a folder without a `.git` file.
    private func orphanItem(_ url: URL, gitWorksInside: Bool?, _ ctx: Context) -> AgentLeftover? {
        let parentPath = Self.canonical(url.deletingLastPathComponent()).path
        for repo in ctx.repos {
            guard Self.worktreeDirs.contains(where: { "\(repo.path)/\($0)" == parentPath }) else { continue }
            let listed = worktrees(of: repo, ctx)
            let listedHere = listed?.contains(where: { $0.url.path == url.path }) == true
            // A plain folder git lists is a live worktree missing its `.git` file: not an orphan, not a candidate.
            if gitWorksInside == nil && listedHere { return nil }
            var problem: String? = nil
            if listed == nil || listedHere || gitWorksInside == true { problem = Self.unverifiedWorktree }
            else { problem = orphanProblem(url, hasGitFile: gitWorksInside != nil, in: repo, ctx) }
            let m = measure(url, ctx)
            return AgentLeftover(url: url, size: m.size, lastModified: m.lastModified, kind: .orphanWorktree,
                                 project: repo, inUse: recentlyChanged(m.lastModified) || inUse(url.path, ctx),
                                 markers: markers(for: url, branch: nil), gitProblem: problem)
        }
        return nil
    }

    static func unreadableEntry(_ path: String) -> String {
        "worktree state could not be verified (unreadable entry: \(path)); ask the user"
    }

    /// nil when nothing ties the worktree folder `url` to a git admin entry; otherwise the gitProblem to report.
    /// With a `.git` file (R17, R18): the file must be readable and name a gitdir (absolute, or relative to the
    /// folder) that does not exist, that lies directly in the containing repo's own common `worktrees/` folder, and
    /// whose id has no entry there. In every case (R17 cross-repo): no entry of ANY scanned repo, the containing one
    /// included, may have a `gitdir` naming this folder's `.git` (a worktree of another project can sit in this one's
    /// worktree folder, and that project may have been renamed). Relative `gitdir` paths (`worktree.useRelativePaths`)
    /// are resolved against their entry folder. Paths are compared canonically, ignoring case. Read failures refuse.
    private func orphanProblem(_ url: URL, hasGitFile: Bool, in repo: URL, _ ctx: Context) -> String? {
        guard let commons = commonDirs(of: repo) else {
            return Self.unreadableEntry(repo.appendingPathComponent(".git/commondir").path)
        }
        if hasGitFile {
            let gitPath = url.appendingPathComponent(".git")
            guard let gitFile = try? String(contentsOf: gitPath, encoding: .utf8) else { return Self.unverifiedWorktree }
            let line = gitFile.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
            guard line.hasPrefix("gitdir:") else { return Self.unverifiedWorktree }
            let named = line.dropFirst(7).trimmingCharacters(in: .whitespaces)
            guard !named.isEmpty else { return Self.unverifiedWorktree }
            let namedPath = named.hasPrefix("/") ? named : url.path + "/" + named
            if fm.fileExists(atPath: namedPath) { return Self.unverifiedWorktree }
            // R18: the admin folder it names must be one of the containing repo's own entries.
            let namedURL = URL(fileURLWithPath: namedPath)
            let namedParent = Self.lenientCanonical(namedURL.deletingLastPathComponent().path).lowercased()
            let ownEntries = commons.map { Self.lenientCanonical($0.appendingPathComponent("worktrees").path).lowercased() }
            guard ownEntries.contains(namedParent) else { return Self.unverifiedWorktree }
            let id = namedURL.standardizedFileURL.lastPathComponent
            guard !id.isEmpty, !id.hasPrefix(".") else { return Self.unverifiedWorktree }
            if commons.contains(where: { fm.fileExists(atPath: $0.appendingPathComponent("worktrees/\(id)").path) }) {
                return Self.unverifiedWorktree
            }
        }

        let mine = Set([url.standardizedFileURL.path, Self.canonical(url).path, Self.physical(url.path)]
            .map { $0.lowercased() })
        var seen = Set<String>()
        for r in [repo] + ctx.repos {
            guard let rCommons = commonDirs(of: r) else {
                return Self.unreadableEntry(r.appendingPathComponent(".git/commondir").path)
            }
            for common in rCommons where seen.insert(common.path.lowercased()).inserted {
                switch entriesName(mine, in: common) {
                case .none: continue
                case .match: return Self.unverifiedWorktree
                case .unreadable(let path): return Self.unreadableEntry(path)
                }
            }
        }
        return nil
    }

    /// realpath of `path`; when it doesn't exist, realpath of its nearest existing ancestor plus the rest, so a
    /// pruned `worktrees/<id>` still compares equal to the same path spelled through a symlink (`/var` vs `/private/var`).
    private static func lenientCanonical(_ path: String) -> String {
        let std = URL(fileURLWithPath: path).standardizedFileURL
        var base = std, rest: [String] = []
        while base.path != "/" {
            if let r = realpath(base.path, nil) {
                defer { free(r) }
                return rest.reversed().reduce(String(cString: r)) { $0 == "/" ? "/" + $1 : $0 + "/" + $1 }
            }
            rest.append(base.lastPathComponent)
            base = base.deletingLastPathComponent()
        }
        return std.path
    }

    /// realpath of `path` exactly as written (`..` resolved physically, as git does); the path itself if that fails.
    private static func physical(_ path: String) -> String {
        guard let resolved = realpath(path, nil) else { return path }
        defer { free(resolved) }
        return String(cString: resolved)
    }

    /// The git dir of a main checkout, canonical, plus the common dir its `commondir` file names, if any.
    /// nil when that file can't be read.
    private func commonDirs(of repo: URL) -> [URL]? {
        let gitDir = repo.appendingPathComponent(".git")
        var dirs = [Self.canonical(gitDir)]
        let file = gitDir.appendingPathComponent("commondir")
        if exists(file).exists {
            guard let raw = try? String(contentsOf: file, encoding: .utf8) else { return nil }
            let p = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !p.isEmpty else { return nil }
            dirs.append(Self.canonical(p.hasPrefix("/") ? URL(fileURLWithPath: p) : gitDir.appendingPathComponent(p)))
        }
        return dirs
    }

    private enum EntryMatch { case none, match, unreadable(String) }

    /// Whether an entry in `<common>/worktrees` has a `gitdir` naming one of `mine` (folder paths, lowercased) or its
    /// `.git`; `.unreadable` names what couldn't be read.
    private func entriesName(_ mine: Set<String>, in common: URL) -> EntryMatch {
        let entries = common.appendingPathComponent("worktrees")
        let e = exists(entries)
        if !e.exists { return .none }
        guard e.dir, let ids = try? fm.contentsOfDirectory(atPath: entries.path) else { return .unreadable(entries.path) }
        for id in ids {
            let entry = entries.appendingPathComponent(id)
            let gitdirFile = entry.appendingPathComponent("gitdir")
            guard fm.fileExists(atPath: gitdirFile.path) else { continue }
            guard let raw = try? String(contentsOf: gitdirFile, encoding: .utf8) else { return .unreadable(gitdirFile.path) }
            let p = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !p.isEmpty else { return .unreadable(gitdirFile.path) }
            let full = p.hasPrefix("/") ? p : entry.path + "/" + p   // relative: against the entry folder
            let gitURL = URL(fileURLWithPath: full)
            let folders = [gitURL.deletingLastPathComponent().standardizedFileURL.path,
                           Self.canonical(gitURL.deletingLastPathComponent()).path,
                           Self.canonical(gitURL).deletingLastPathComponent().path,
                           URL(fileURLWithPath: Self.physical(full)).deletingLastPathComponent().path]
            if folders.contains(where: { mine.contains($0.lowercased()) }) { return .match }
        }
        return .none
    }

    private func taskItem(_ url: URL, kind: AgentLeftover.Kind, _ ctx: Context) -> AgentLeftover? {
        let m = measure(url, ctx)
        guard let modified = m.lastModified,
              modified <= now.addingTimeInterval(-Self.taskIdleDays * 86_400) else { return nil }
        var facts = GitFacts()
        if kind == .taskClone { facts = gitFacts(url, allBranches: true, stash: true) }
        return AgentLeftover(url: url, size: m.size, lastModified: modified, kind: kind, project: nil,
                             unpushedCommits: facts.unpushed, dirtyFiles: facts.dirty,
                             inUse: inUse(url.path, ctx), markers: bbMarkers(url) ? [.bb] : [],
                             gitProblem: facts.problem, hasStash: facts.stash)
    }

    private func regenerableItem(_ url: URL, in repo: URL, _ ctx: Context) -> AgentLeftover? {
        guard Self.regenerableNames.contains(url.lastPathComponent), !isSymlink(url),
              repoIdleSince(repo, ctx).map({ $0 <= now.addingTimeInterval(-Self.repoIdleDays * 86_400) }) == true,
              git.run(["check-ignore", "-q", "--", url.lastPathComponent], in: repo).status == 0 else { return nil }
        let m = measure(url, ctx)
        return AgentLeftover(url: url, size: m.size, lastModified: m.lastModified, kind: .regenerable,
                             project: repo, inUse: inUse(url.path, ctx))
    }

    /// Newest change in a checkout, computed once per repo. Skips regenerable folders (installs touch those),
    /// the repo's worktree folders, and git internals other than the files that move on commit/checkout/stage.
    private func repoIdleSince(_ repo: URL, _ ctx: Context) -> Date? {
        if let cached = ctx.idleCache[repo.path] { return cached }
        var newest: Date?
        func consider(_ d: Date?) { if let d, newest.map({ d > $0 }) ?? true { newest = d } }
        func entries(_ dir: URL) -> [URL] {
            (try? fm.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil, options: [])) ?? []
        }
        for entry in entries(repo) {
            let name = entry.lastPathComponent
            if name == ".git" || Self.regenerableNames.contains(name) || name == ".worktrees"
                || name == ".codex-worktrees" { continue }
            if name == ".claude" {
                consider((try? entry.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate)
                for sub in entries(entry) where sub.lastPathComponent != "worktrees" { consider(newestModified(sub)) }
                continue
            }
            consider(newestModified(entry))
        }
        for f in ["index", "HEAD", "logs/HEAD", "FETCH_HEAD"] {
            let u = repo.appendingPathComponent(".git/\(f)")
            consider((try? u.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate)
        }
        ctx.idleCache[repo.path] = .some(newest)
        return newest
    }
}
