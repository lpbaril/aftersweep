# Porting the Swift tests

Every Swift test that applies off the Mac gets a Rust test with the same name in snake_case.
A Swift test that cannot apply off the Mac is listed here with one line saying why.

| Swift test | Rust test | status |
| --- | --- | --- |
| `testRepoConfigCannotRunCommandsDuringScan` | `git::repo_config_cannot_run_commands_during_scan` | ported (runner level; the scan-level check comes with the scanner) |
| `testRepoFilterDriversAreNeverRun` | `git::repo_filter_drivers_are_never_run` | ported (runner level; the scan-level `gitProblem` checks come with the scanner) |
| `testGitThatSleepsPastTheTimeoutFails` | `git::git_that_sleeps_past_the_timeout_fails` | ported, Unix only: the fake git is a `#!/bin/sh` script, which Windows can't start directly; on Windows the timeout (and killing everything git started) is covered by `git::timed_out_run_kills_the_whole_process_tree`, whose fake git is a `.bat` |
| `testChildHoldingThePipeOpenIsBounded` | `git::child_holding_the_pipe_open_is_bounded` | ported, Unix only: same reason and same Windows coverage |
| `testTimedOutGitIsAGitProblemNeverClean` | `git::timed_out_git_is_a_git_problem_never_clean` | ported (runner level), Unix only: same reason; the scan-level `gitProblem` check comes with the scanner |
| `testBareRepositoryIsNeverFoundImplicitly` | `git::bare_repository_is_never_found_implicitly` | ported |
