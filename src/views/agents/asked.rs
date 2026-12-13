//! Pull requests someone asked you to review outside GitHub — a DM a plugin read and handed
//! over (`kyde pr review <url>`, `pr_cli`). Each joins the Pull Requests button's list as one
//! GitHub asked you to review does, until it's closed; nothing starts by itself.

use super::*;
use kyde_git::github::PrActivity;

impl Kyde {
    /// `from` (their name where they asked) asked you to review the pull request at `url`:
    /// find which of your projects it's in, from their git remotes, and add it to the Pull
    /// Requests button's list — off the UI thread (git, `gh`).
    pub(crate) fn agents_asked(&mut self, url: String, from: String, cx: &mut Context<Self>) {
        let Some((repo, number)) = kyde_git::github::parse_pr_url(&url) else {
            return;
        };
        let spaces: Vec<PathBuf> = self
            .agents
            .cfg
            .spaces
            .iter()
            .filter(|s| !s.scratch && self.agents.git_spaces.contains(&s.path))
            .map(|s| s.path.clone())
            .collect();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let space = spaces
                        .into_iter()
                        .find(|s| kyde_git::github::repo_slugs(s).contains(&repo))?;
                    let pr = kyde_git::github::asked_pr(&space, number);
                    Some((space, pr))
                })
                .await;
            this.update(cx, |this, cx| {
                this.agents_asked_found(&url, from, number, found, cx);
            })
            .ok();
        })
        .detach();
    }

    /// What [`agents_asked`](Self::agents_asked) found: the project the pull request is in
    /// and how it stands — added to the list when it's open and someone else's, else a note
    /// saying why not.
    fn agents_asked_found(
        &mut self,
        url: &str,
        from: String,
        number: u64,
        found: Option<(PathBuf, Result<Option<PrActivity>, kyde_git::GitError>)>,
        cx: &mut Context<Self>,
    ) {
        let who = if from.is_empty() {
            "Someone".to_string()
        } else {
            from.clone()
        };
        let note = match found {
            None => format!("{who} asked you to review {url} — not in any project you have here"),
            Some((_, Err(e))) => format!(
                "{who} asked you to review #{number}, but it couldn't be read: {}",
                crate::agents::git_reason(&e.to_string())
            ),
            Some((_, Ok(None))) => {
                format!("{who} asked you to review #{number} — it's closed, or your own")
            }
            Some((space, Ok(Some(a)))) => {
                let note = format!(
                    "{who} asked you to review #{number}: {} — it's in the Pull Requests button",
                    a.pr.title
                );
                self.agents.cfg.asked.insert(
                    kyde_config::agents::pr_key(&space, number),
                    kyde_config::agents::Asked {
                        from,
                        url: url.to_string(),
                    },
                );
                self.agents_save(cx);
                let list = self.agents.pr_activity.entry(space).or_default();
                match list.iter_mut().find(|l| l.pr.number == number) {
                    Some(found) => found.asked |= !found.mine,
                    None => list.push(a),
                }
                if self.bulk_prs_win.is_some() {
                    self.agents.bulk = self.agents_bulk_targets();
                }
                note
            }
        };
        self.agents.note = Some(note);
        cx.notify();
    }
}
