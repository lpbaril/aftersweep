import Foundation

/// Finds project data that a repository's own files point to (a private eval-data folder named in `.gitignore`
/// or docs, say), so the leftover detector never lists it. It only reads text files; nothing here deletes or
/// changes anything.
public struct ProjectDataGuard {
    public let home: URL

    static let maxFilesPerProject = 200
    static let maxBytesPerFile = 512 * 1024
    private static let skippedDirectories: Set<String> = ["node_modules", ".git", "target", "build", "dist", ".venv"]

    public init(home: URL) {
        self.home = URL(fileURLWithPath: Self.realPath(home.standardizedFileURL.path))
    }

    // MARK: Table

    /// A file that names a protected path: `file` is relative to `project` (a normalized path).
    public struct NamedBy: Hashable, Sendable, Comparable {
        public let project: String
        public let file: String
        public static func < (a: NamedBy, b: NamedBy) -> Bool { (a.file, a.project) < (b.file, b.project) }
    }

    /// Protected path -> the files that name it.
    public typealias Table = [URL: [NamedBy]]

    /// Protected path -> the files (relative to their project) that name it, and which project each belongs to.
    public func protectedPaths(projects: [URL]) -> Table {
        var named: [String: Set<NamedBy>] = [:]
        for project in projects {
            let owner = Self.normalized(project.path)
            for (relative, text) in projectTexts(project) {
                let by = NamedBy(project: owner, file: relative)
                for path in homePaths(in: text) {
                    named[path, default: []].insert(by)
                    let resolved = Self.realPath(path)
                    if resolved != path { named[resolved, default: []].insert(by) }
                }
            }
        }
        var table: Table = [:]
        for (path, files) in named { table[URL(fileURLWithPath: path, isDirectory: false)] = files.sorted() }
        return table
    }

    /// True when `url` is one of the protected paths, is inside one, or contains one (removing it would remove
    /// the named data). Compared as plain paths (trailing slash ignored, symlinks resolved, case-insensitive:
    /// the safe direction on a case-insensitive volume).
    ///
    /// `project` is the candidate's containing project root, when it has one. A named path that is that root, or a
    /// folder above it, does not protect the candidate through the "inside" rule when the naming file belongs to
    /// that same project: a project naming itself (or a folder holding it) is not naming data (R22). Another
    /// project's files naming it still protect. Equality, "contains", and named paths strictly inside the project
    /// always protect.
    public func isProtected(_ url: URL, in table: Table, project: URL? = nil) -> Bool {
        namedIn(url, in: table, project: project) != nil
    }

    /// The files naming the protected path(s) that `url` is, is inside, or contains; nil when not protected.
    public func namedIn(_ url: URL, in table: Table, project: URL? = nil) -> [String]? {
        guard !table.isEmpty else { return nil }
        var rootForms: [String] = []
        if let project {
            let root = Self.normalized(project.path)
            rootForms.append(root.lowercased())
            let real = Self.realPath(root)
            if real != root { rootForms.append(real.lowercased()) }
        }
        /// A named ancestor that is the project root or above it (R22).
        func isRootOrAbove(_ path: String) -> Bool {
            let p = path.lowercased()
            return rootForms.contains { $0 == p || $0.hasPrefix(p + "/") }
        }
        /// The naming file belongs to the candidate's own project.
        func isOwn(_ by: NamedBy) -> Bool {
            rootForms.contains(by.project.lowercased()) || rootForms.contains(Self.realPath(by.project).lowercased())
        }
        var index: [String: [NamedBy]] = [:]
        for (key, files) in table { index[Self.normalized(key.path).lowercased(), default: []] += files }
        let given = Self.normalized(url.path)
        var candidates = [given]
        let resolved = Self.realPath(given)
        if resolved != given { candidates.append(resolved) }
        var files = Set<String>()
        for candidate in candidates {
            var path = candidate
            var isSelf = true
            while path.count > 1 {
                if let hit = index[path.lowercased()] {
                    let exempt = !isSelf && isRootOrAbove(path)
                    files.formUnion(hit.filter { !exempt || !isOwn($0) }.map(\.file))
                }
                isSelf = false
                path = (path as NSString).deletingLastPathComponent
            }
            let below = candidate.lowercased() + "/"
            for (key, hit) in index where key.hasPrefix(below) { files.formUnion(hit.map(\.file)) }
        }
        return files.isEmpty ? nil : files.sorted()
    }

    // MARK: Reading

    private func projectTexts(_ project: URL) -> [(String, String)] {
        let fm = FileManager.default
        let base = project.standardizedFileURL
        var relatives: [String] = []
        func addFile(_ rel: String) { if !relatives.contains(rel) { relatives.append(rel) } }

        // Most specific first, so the per-project cap only ever drops docs: .gitignore, READMEs, agent notes, then
        // eval/**/*.md and eval/*.toml, then docs/**/*.md.
        addFile(".gitignore")
        let top = ((try? fm.contentsOfDirectory(atPath: base.path)) ?? []).sorted()
        for name in top where name.hasPrefix("README") { addFile(name) }
        addFile("AGENTS.md"); addFile("CLAUDE.md")
        for rel in markdownFiles(under: base.appendingPathComponent("eval"), prefix: "eval") { addFile(rel) }
        let evalTop = ((try? fm.contentsOfDirectory(atPath: base.appendingPathComponent("eval").path)) ?? []).sorted()
        for name in evalTop where name.lowercased().hasSuffix(".toml") { addFile("eval/\(name)") }
        for rel in markdownFiles(under: base.appendingPathComponent("docs"), prefix: "docs") { addFile(rel) }

        var texts: [(String, String)] = []
        for rel in relatives {
            if texts.count >= Self.maxFilesPerProject { break }
            if let text = readText(base.appendingPathComponent(rel)) { texts.append((rel, text)) }
        }
        return texts
    }

    private func markdownFiles(under dir: URL, prefix: String) -> [String] {
        guard let en = FileManager.default.enumerator(atPath: dir.path) else { return [] }
        var found: [String] = []
        while let rel = en.nextObject() as? String {
            let name = (rel as NSString).lastPathComponent
            switch en.fileAttributes?[.type] as? FileAttributeType {
            case .typeDirectory?:
                if Self.skippedDirectories.contains(name) || name.hasPrefix(".") { en.skipDescendants() }
            case .typeRegular?:
                if name.lowercased().hasSuffix(".md") { found.append("\(prefix)/\(rel)") }
            default: break   // symlinks and anything else are never followed
            }
            if found.count > 5_000 { break }
        }
        return found.sorted()
    }

    /// The first 512 KB of a regular, non-symlink file as text; nil when it is not one or cannot be read.
    private func readText(_ url: URL) -> String? {
        guard let v = try? url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
              v.isRegularFile == true, v.isSymbolicLink != true,
              let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard let data = try? handle.read(upToCount: Self.maxBytesPerFile) else { return nil }
        return String(decoding: data, as: UTF8.self)
    }

    // MARK: Parsing

    private static let terminators: Set<Character> = ["`", "\"", "'", "(", ")", "[", "]", ",", ";", "|"]
    private static let boundaryBlockers: Set<Character> = ["/", "~", "_", "-", ".", ">", "<"]

    /// Absolute paths (under this home) of every `~/…`, `<home>/…` or `<home path>/…` token in `text`.
    /// A component containing `<`, `{` or `*` ends the path; bare home names nothing.
    func homePaths(in text: String) -> [String] {
        let chars = Array(text)
        let homePrefix = Array(home.path + "/")
        let prefixes: [[Character]] = [Array("~/"), Array("<home>/"), homePrefix]
        var result: [String] = []
        var i = 0
        while i < chars.count {
            let c = chars[i]
            guard c == "~" || c == "<" || c == "/" else { i += 1; continue }
            if i > 0, chars[i - 1].isLetter || chars[i - 1].isNumber || Self.boundaryBlockers.contains(chars[i - 1]) {
                i += 1; continue
            }
            guard let prefix = prefixes.first(where: { i + $0.count <= chars.count && Array(chars[i..<(i + $0.count)]) == $0 }) else {
                i += 1; continue
            }
            var j = i + prefix.count
            while j < chars.count, !chars[j].isWhitespace, !Self.terminators.contains(chars[j]) { j += 1 }
            if let path = absolutePath(String(chars[(i + prefix.count)..<j])) { result.append(path) }
            i = max(j, i + 1)
        }
        return result
    }

    private func absolutePath(_ token: String) -> String? {
        var parts: [String] = []
        for raw in token.split(separator: "/", omittingEmptySubsequences: true) {
            var comp = String(raw)
            if comp.contains(where: { $0 == "<" || $0 == "{" || $0 == "*" }) { break }
            while let last = comp.last, ".,:;!?".contains(last) { comp.removeLast() }
            if comp.isEmpty || comp == "." || comp == ".." { break }
            parts.append(comp)
            if comp != String(raw) { break }   // trailing sentence punctuation ends the path
        }
        guard !parts.isEmpty else { return nil }
        return home.path + "/" + parts.joined(separator: "/")
    }

    // MARK: Paths

    private static func normalized(_ path: String) -> String {
        var p = URL(fileURLWithPath: path).standardizedFileURL.path
        while p.count > 1, p.hasSuffix("/") { p.removeLast() }
        return p
    }

    /// realpath, not resolvingSymlinksInPath(), which strips the /private prefix; unchanged when it does not exist.
    private static func realPath(_ path: String) -> String {
        guard let resolved = realpath(path, nil) else { return normalized(path) }
        defer { free(resolved) }
        return String(cString: resolved)
    }
}
