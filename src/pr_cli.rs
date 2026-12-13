//! `kyde pr …` — pull requests from outside the Kyde window: `review` hands the running Kyde
//! one someone asked you to review (a plugin reading your DMs, `plugin_host`), and `fixed`
//! notes on a pull request a small fix a review agent pushed to it.

/// The subcommands — `kyde pr <one of these>`; anything else opens `./pr` as before.
pub(crate) const COMMANDS: [&str; 3] = ["review", "fixed", "help"];

const HELP: &str = "\
kyde pr — pull requests, from outside the Kyde window

  kyde pr review <url> [--from <who>]
        someone asked you to review this pull request (a plugin read it in a DM): it joins
        the Pull Requests button's list in Kyde — nothing starts by itself. Exits 1 when
        Kyde isn't running to take it.
  kyde pr fixed <number> <file>:<line> <what you changed>
        after pushing a small fix to pull request <number> of the repo here: leave a review
        comment on that line saying what changed, and resolve it.
";

/// Run `kyde pr <args…>`; the process's exit code.
pub(crate) fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("review") => review(&args[1..]),
        Some("fixed") => fixed(&args[1..]),
        _ => {
            print!("{HELP}");
            0
        }
    }
}

fn fail(why: &str) -> i32 {
    eprintln!("kyde pr: {why}");
    1
}

/// `review <url> [--from <who>]`.
fn review(args: &[String]) -> i32 {
    let (mut url, mut from) = (None, String::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--from" => from = it.next().cloned().unwrap_or_default(),
            _ if url.is_none() => url = Some(a.clone()),
            other => return fail(&format!("unexpected {other:?}")),
        }
    }
    let Some(url) = url.filter(|u| kyde_git::github::parse_pr_url(u).is_some()) else {
        return fail("give a pull request link: https://github.com/<owner>/<repo>/pull/<n>");
    };
    if crate::instance::try_send(&crate::instance::Request::Review { url, from }) {
        0
    } else {
        fail("Kyde isn't running to take it")
    }
}

/// `fixed <number> <file>:<line> <what you changed>`, in the pull request's repo.
fn fixed(args: &[String]) -> i32 {
    const USAGE: &str = "usage: kyde pr fixed <number> <file>:<line> <what you changed>";
    let [number, at, what @ ..] = args else {
        return fail(USAGE);
    };
    let what = what.join(" ");
    let number = number.trim_start_matches('#').parse::<u64>().ok();
    let at = at
        .rsplit_once(':')
        .and_then(|(file, line)| Some((file, line.parse::<u64>().ok()?)));
    let (Some(number), Some((file, line))) = (number, at) else {
        return fail(USAGE);
    };
    if what.trim().is_empty() {
        return fail(USAGE);
    }
    let Ok(dir) = std::env::current_dir() else {
        return fail("no working directory");
    };
    match kyde_git::github::note_fixed(&dir, number, file, line, &what) {
        Ok(()) => {
            println!("Noted on #{number} at {file}:{line}, and resolved.");
            0
        }
        // GitHub refuses a note on a line the pull request doesn't change: say so plainly.
        Err(kyde_git::GitError::Command { stderr, .. }) if stderr.contains("422") => {
            fail(&format!(
                "{} — a note can only go on a line this pull request changes, in the file as \
             pushed (push the fix first)",
                stderr.trim()
            ))
        }
        Err(kyde_git::GitError::Command { stderr, .. }) => fail(stderr.trim()),
        Err(e) => fail(&e.to_string()),
    }
}
