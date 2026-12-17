import Foundation

/// Runs the system `git` for read-only questions about a repository.
/// Always passes `--no-optional-locks` (so asking never rewrites the index) and never prompts.
/// Always passes `--attr-source=<empty tree>` too, so no `.gitattributes` in the folder is read and no filter or
/// textconv driver can be selected by one, even if the agent writes it between a check and the command (git 2.40+).
/// `.git/info/attributes` is still read (no option turns it off): callers refuse repos that have one.
/// Signature checks, pagers and gpg are switched off on the command line, which beats any repo config.
/// Every run has a hard timeout: an agent can make git block (an include naming a FIFO, say), so a run that takes
/// longer is killed and reported as failed, never as an empty answer.
public struct GitRunner: Sendable {
    public let executable: URL
    public let timeout: TimeInterval

    /// Status a run reports when it was killed for taking longer than `timeout`; its stderr says "git timed out".
    public static let timedOutStatus: Int32 = 124

    public init(executable: URL = URL(fileURLWithPath: "/usr/bin/git"), timeout: TimeInterval = 30) {
        self.executable = executable
        self.timeout = timeout
    }

    private final class Box: @unchecked Sendable { let lock = NSLock(); var data = Data() }

    /// git's well-known empty tree.
    static let emptyTree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904"

    private final class Support: @unchecked Sendable {
        let lock = NSLock()
        var known: [String: Bool] = [:]
    }
    private static let support = Support()

    /// False when this git rejects `--attr-source` (older than 2.40): its answers can't be trusted to be filter-free,
    /// so callers treat every git fact as unknown. Checked once per executable.
    public var supportsAttrSource: Bool {
        let s = Self.support, key = executable.path
        s.lock.lock()
        if let v = s.known[key] { s.lock.unlock(); return v }
        s.lock.unlock()
        let ok = run(["version"], in: URL(fileURLWithPath: "/")).status == 0
        s.lock.lock(); s.known[key] = ok; s.lock.unlock()
        return ok
    }

    /// Options that come before every command. Command-line `-c` beats the repository's own config.
    /// `status.showUntrackedFiles=all` and `core.excludesFile=/dev/null` keep repo settings from hiding new files.
    static let fixedOptions = [
        "--no-optional-locks", "--no-pager",
        "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null",
        "-c", "core.untrackedCache=false", "-c", "core.attributesFile=/dev/null",
        "-c", "status.showUntrackedFiles=all", "-c", "core.excludesFile=/dev/null",
        "-c", "safe.bareRepository=explicit",
        // Repo config must not switch these checks off: stat checks stay on, merges and root commits are always
        // diffed, replace refs are ignored. (A hand-forged index can still hide a same-size edit; see dirtyFacts.)
        "-c", "core.trustctime=true", "-c", "core.checkStat=default", "-c", "core.ignoreStat=false",
        "-c", "log.diffMerges=separate", "-c", "log.showRoot=true", "--no-replace-objects",
        "-c", "log.showSignature=false", "-c", "gpg.program=/usr/bin/false",
        "-c", "gpg.openpgp.program=/usr/bin/false", "-c", "gpg.ssh.program=/usr/bin/false",
        "-c", "gpg.x509.program=/usr/bin/false", "-c", "core.pager=cat",
        "--attr-source=\(emptyTree)",
    ]

    /// The one rule for "new files that hold work", used both to report a leftover dirty and to save its new files:
    /// every untracked file except those a `.gitignore` ignores. `.git/info/exclude` and any `core.excludesFile` are
    /// never read (they live outside the tree, where the agent can hide work), and `status.showUntrackedFiles` doesn't
    /// apply to `ls-files`. Which `.gitignore` files may count is checked separately (`AgentLeftoverDetector`).
    public static let untrackedFiles = ["ls-files", "--others", "--exclude-per-directory=.gitignore", "-z"]

    /// Runs git in `dir`; `input` (if any) is written to its standard input. After `timeout` seconds git is killed
    /// and the result is `timedOutStatus` with "git timed out" in stderr.
    public func run(_ args: [String], in dir: URL, input: Data? = nil) -> (status: Int32, out: String, err: String) {
        let p = Process()
        p.executableURL = executable
        // Repos here were made by agents: never let their config or hooks run commands during a read.
        p.arguments = Self.fixedOptions + args
        p.currentDirectoryURL = dir
        var env = ProcessInfo.processInfo.environment.filter { !$0.key.hasPrefix("GIT_") }
        env["GIT_TERMINAL_PROMPT"] = "0"
        // Ignore the user's and system's git config and attributes: only the repo itself is consulted.
        env["GIT_CONFIG_NOSYSTEM"] = "1"
        env["GIT_CONFIG_GLOBAL"] = "/dev/null"
        env["GIT_ATTR_NOSYSTEM"] = "1"
        env["GIT_PAGER"] = "cat"
        p.environment = env
        let outPipe = Pipe(), errPipe = Pipe()
        p.standardOutput = outPipe
        p.standardError = errPipe
        let inPipe = input.map { _ in Pipe() }
        p.standardInput = inPipe ?? FileHandle.nullDevice
        let r = Self.launch(p, out: outPipe, err: errPipe, timeout: timeout) {
            if let inPipe, let input {
                let handle = inPipe.fileHandleForWriting
                _ = fcntl(handle.fileDescriptor, F_SETNOSIGPIPE, 1)   // git exiting early must not kill us
                DispatchQueue.global().async {
                    try? handle.write(contentsOf: input)
                    try? handle.close()
                }
            }
        }
        if r.timedOut {
            return (Self.timedOutStatus, String(decoding: r.out, as: UTF8.self),
                    String(decoding: r.err, as: UTF8.self) + "git timed out after \(Int(timeout)) s\n")
        }
        return (r.status, String(decoding: r.out, as: UTF8.self), String(decoding: r.err, as: UTF8.self))
    }

    /// Starts `p`, drains both pipes concurrently (so a chatty command can't fill a pipe and hang) and waits at most
    /// `timeout` seconds. On timeout the process is killed (SIGKILL) and the pipes are given a moment to close; a
    /// child that keeps them open is not waited for. `started` runs right after launch.
    static func launch(_ p: Process, out outPipe: Pipe, err errPipe: Pipe, timeout: TimeInterval,
                       started: () -> Void = {}) -> (status: Int32, out: Data, err: Data, timedOut: Bool) {
        let exited = DispatchSemaphore(value: 0)
        p.terminationHandler = { _ in exited.signal() }
        do { try p.run() } catch { return (-1, Data(), Data("\(error)".utf8), false) }
        started()
        let out = Box(), err = Box(), group = DispatchGroup()
        for (pipe, box) in [(outPipe, out), (errPipe, err)] {
            group.enter()
            DispatchQueue.global().async {
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                box.lock.lock(); box.data = data; box.lock.unlock()
                group.leave()
            }
        }
        func collected() -> (Data, Data) {
            out.lock.lock(); err.lock.lock(); defer { err.lock.unlock(); out.lock.unlock() }
            return (out.data, err.data)
        }
        let deadline = DispatchTime.now() + timeout
        if exited.wait(timeout: deadline) == .timedOut {
            kill(p.processIdentifier, SIGKILL)
            _ = exited.wait(timeout: .now() + 5)
            _ = group.wait(timeout: .now() + 1)
            let (o, e) = collected()
            return (timedOutStatus, o, e, true)
        }
        // It exited, but a child it started may still hold the pipes open: that counts as a timeout too.
        if group.wait(timeout: max(deadline, .now() + 1)) == .timedOut {
            let (o, e) = collected()
            return (timedOutStatus, o, e, true)
        }
        let (o, e) = collected()
        return (p.terminationStatus, o, e, false)
    }
}

