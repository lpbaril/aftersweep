import Foundation
@testable import AftersweepCore

/// A fake Mac on a temp folder: <tmp>/home, <tmp>/Library, <tmp>/Applications.
final class FakeMac {
    let root: URL
    let layout: Layout
    let fm = FileManager.default

    init() {
        let tmp = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("aftersweep-tests-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
        // Use the real path (/private/var/...) so it matches what directory listings return.
        root = URL(fileURLWithPath: realpath(tmp.path, nil).map { String(cString: $0) } ?? tmp.path)
        let home = root.appendingPathComponent("home")
        layout = Layout(home: home, systemLibrary: root.appendingPathComponent("Library"),
                        appRoots: [root.appendingPathComponent("Applications")], asksMacOSForAppNames: false)
        for d in [home.appendingPathComponent("Library"), layout.systemLibrary, layout.appRoots[0]] {
            try? fm.createDirectory(at: d, withIntermediateDirectories: true)
        }
    }

    deinit { try? fm.removeItem(at: root) }

    /// A remover that moves things into this fake Mac's own Trash (never the real one),
    /// renaming like Finder when the name is taken.
    func remover(_ policy: SafetyPolicy) -> Remover {
        var r = Remover(layout: layout, policy: policy)
        r.allowAdmin = false
        let trash = layout.trash
        r.trashMover = { url in
            try FileManager.default.createDirectory(at: trash, withIntermediateDirectories: true)
            var dest = trash.appendingPathComponent(url.lastPathComponent)
            var n = 2
            while FileManager.default.fileExists(atPath: dest.path) {
                dest = trash.appendingPathComponent("\(url.deletingPathExtension().lastPathComponent) \(n)")
                    .appendingPathExtension(url.pathExtension)
                n += 1
            }
            try FileManager.default.moveItem(at: url, to: dest)
            return dest
        }
        return r
    }

    @discardableResult
    func file(_ url: URL, bytes: Int = 10) -> URL {
        try? fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        fm.createFile(atPath: url.path, contents: Data(repeating: 1, count: bytes))
        return url
    }

    @discardableResult
    func dir(_ url: URL) -> URL {
        try? fm.createDirectory(at: url, withIntermediateDirectories: true)
        file(url.appendingPathComponent("data.bin"))
        return url
    }

    @discardableResult
    func app(_ name: String, bundleID: String, executable: String? = nil, in folder: URL? = nil,
             appStore: Bool = false) -> URL {
        let url = (folder ?? layout.appRoots[0]).appendingPathComponent("\(name).app")
        let contents = url.appendingPathComponent("Contents")
        try? fm.createDirectory(at: contents.appendingPathComponent("MacOS"), withIntermediateDirectories: true)
        let info: NSDictionary = [
            "CFBundleIdentifier": bundleID, "CFBundleName": name,
            "CFBundleExecutable": executable ?? name, "CFBundleShortVersionString": "1.0",
        ]
        info.write(to: contents.appendingPathComponent("Info.plist"), atomically: true)
        file(contents.appendingPathComponent("MacOS/\(executable ?? name)"), bytes: 100)
        if appStore { file(contents.appendingPathComponent("_MASReceipt/receipt")) }
        return url
    }

    // MARK: git helpers (real /usr/bin/git, only ever inside this fake Mac's temp folder)

    /// Runs git with a local identity so commits work without any global config.
    @discardableResult
    func git(_ args: [String], in dir: URL) -> String {
        let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com",
                        "-c", "commit.gpgsign=false", "-c", "protocol.file.allow=always"]
        let r = GitRunner().run(identity + args, in: dir)
        if r.status != 0 { print("git \(args.joined(separator: " ")) failed (\(r.status)): \(r.err)") }
        return r.out
    }

    /// A git repository on branch `main` with one commit.
    @discardableResult
    func gitRepo(_ url: URL) -> URL {
        try? fm.createDirectory(at: url, withIntermediateDirectories: true)
        git(["init", "-q", "-b", "main"], in: url)
        file(url.appendingPathComponent("README.md"))
        git(["add", "-A"], in: url)
        git(["commit", "-q", "-m", "init"], in: url)
        return url
    }

    /// Makes `url` and everything inside it look untouched for `days` days (sets mtimes recursively).
    func age(_ url: URL, days: Double) {
        let date = Date().addingTimeInterval(-days * 86_400)
        let attrs: [FileAttributeKey: Any] = [.modificationDate: date]
        if let en = fm.enumerator(at: url, includingPropertiesForKeys: nil, options: []) {
            for case let u as URL in en { try? fm.setAttributes(attrs, ofItemAtPath: u.path) }
        }
        try? fm.setAttributes(attrs, ofItemAtPath: url.path)
    }
}
