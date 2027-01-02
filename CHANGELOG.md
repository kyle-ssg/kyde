# Changelog

All notable changes to Kyde are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
See [RELEASING.md](RELEASING.md) for how releases are cut.

## Unreleased

### Features

* **linux:** ship a Linux AppImage (`kyde-linux-x86_64.AppImage`) with every release again
* **linux:** the menu bar's items (Open, Recent Projects, Settings, Plugins, What's New, FPS monitor, Clear Data & Restart, Quit) behind a ☰ button in the title strip
* **linux:** agent alerts play their chime, and show a desktop notification while Kyde is in the background
* **terminal:** drop files on a terminal or agent tab to type in their paths, quoted for the shell (Claude Code takes a dropped image as pasted)
* **linux:** a File / View / Help menu bar where the window manager draws the title bar, in one row with the project switcher; F10 opens it, Alt + the underlined letter opens a menu, and Settings → Appearance → Menu bar picks the menu bar or the ☰ button
* **linux:** Match desktop (Settings → Appearance → Theme): the terminal takes your terminal app's font, the editor and UI your desktop's fonts, and the colours your desktop's dark preference, accent and GTK theme or KDE colour scheme; whatever Kyde can't read or draw stays its own
* **linux:** Settings → Appearance → Terminal → Your terminal: the terminal and agent tabs take your terminal app's background, text, 16 ANSI colours, bold and cursor colours and font, under any theme (GNOME Terminal, MATE Terminal, Xfce Terminal, Konsole, kitty, Alacritty, Ptyxis palettes of your own); Match desktop turns it on, and Kyde (the default) keeps Kyde's terminal
* **linux:** Settings → Appearance → Text → Your desktop's: text drawn as your desktop draws it, antialiased or crisp and with its hinting (from the X resources your desktop publishes, else its gsettings, else fontconfig), from the next start; Match desktop turns it on, and Kyde (the default) keeps Kyde's text exactly as before. Kyde now carries a small patch to cosmic-text, gpui's Linux text renderer, in `vendor/`

### Bug Fixes

* **linux:** group Kyde's windows under its own dock icon (window app id matches the `.desktop` entry)
* **linux:** no second, empty title strip under the window manager's title bar on X11; on Wayland desktops that don't draw one (GNOME), Kyde draws its own with move, resize and window buttons
* **linux:** Kyde's icon on its windows on X11, even when the AppImage isn't installed
* **linux:** the `ky` shell command installed from the AppImage keeps working after Kyde quits
* **linux:** the update banner's Download opens the release page with the system URL handler instead of fetching a macOS zip
* **linux:** shortcuts are on Ctrl instead of the Super key the desktop takes; in the terminal Ctrl + a letter goes to the shell (`Ctrl+C` interrupts) and the terminal's own keys take `Ctrl+Shift`; `Ctrl+←` / `Ctrl+→` move by word in the editor
* **linux:** Ctrl+click follows imports, multi-selects files for Compare and opens terminal links
* **linux:** tooltips, hints and Settings → Keymap write shortcuts as `Ctrl+Shift+O`, not `⌘⇧O`
* **linux:** Back / Forward, next / previous agent, agent tabs and Sort Lines take keys Linux desktops leave free (`Alt+←/→`, `Ctrl+Alt+PageDown/PageUp`, `Ctrl+PageDown/PageUp`, `F9`); the terminal leaves `Ctrl+Shift+K` to Push
* **linux:** shortcuts written with Shift + a symbol bind on every keyboard layout, read from the active layout
* **linux:** a dead key (´ ¨ ¸ or the grave accent, e.g. AltGr+= on a UK layout) no longer crashes Kyde on X11 with ibus; Kyde composes it itself when ibus only carries plain layouts
* **linux:** Reveal in File Manager and Open in Terminal work; the terminal is yours (`$TERMINAL`, then your desktop's preferred terminal)
* **linux:** paste files copied in a file manager into the tree, and middle-click paste the primary selection in the editor and terminal
* **terminal:** fall back to your login shell, not a missing `/bin/zsh`, when `SHELL` is unset
* **linux:** keep the single-instance socket in `$XDG_RUNTIME_DIR`, not the shared `/tmp`
* show "Live refresh off" in the status bar when the OS won't watch the project (e.g. Linux's inotify watch limit)
* say when the folder picker can't open (no XDG desktop portal) instead of doing nothing
* a second Open (or Add Project) while the folder picker is open waits for it, instead of opening another picker that can hide behind the first
* **linux:** a Kyde built from a shell inside the AppImage links `ky` to itself, not the AppImage
* relay Enter to the embedded terminal instead of consuming it as an app confirmation shortcut
* keep Windows builds compiling when Unix-only single-instance IPC is unavailable
* use the system command shell when opening the embedded terminal on Windows
* **linux:** the AppImage starts on glibc 2.35 and newer (Ubuntu 22.04, Debian 12, Linux Mint 21), not only on 2.39+

## [2.35.3](https://github.com/kyle-ssg/kyde/compare/kyde-v2.35.2...kyde-v2.35.3) (2027-01-02)


### Bug Fixes

* **preview:** a wide image opens with the whole picture in view ([#342](https://github.com/kyle-ssg/kyde/issues/342)) ([8134a56](https://github.com/kyle-ssg/kyde/commit/8134a56756c56ada14ef8a360a26e5611a6cc1ca))

## [2.35.2](https://github.com/kyle-ssg/kyde/compare/kyde-v2.35.1...kyde-v2.35.2) (2027-01-01)


### Bug Fixes

* **agents:** a worktree whose folder is gone says so, and new tabs skip it ([#340](https://github.com/kyle-ssg/kyde/issues/340)) ([d95b7ec](https://github.com/kyle-ssg/kyde/commit/d95b7ec7b31dd28e72ef538b5464c95416a203d4))

## [2.35.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.35.0...kyde-v2.35.1) (2027-01-01)


### Bug Fixes

* **agents:** Clean Up ticks a deleted worktree whose agent is at its prompt ([#338](https://github.com/kyle-ssg/kyde/issues/338)) ([b1558f2](https://github.com/kyle-ssg/kyde/commit/b1558f2d87ab094dda250473d014dc9609bca1e1))

## [2.35.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.34.1...kyde-v2.35.0) (2026-12-31)


### Features

* **agents:** find searches just your messages by default ([#336](https://github.com/kyle-ssg/kyde/issues/336)) ([0976d42](https://github.com/kyle-ssg/kyde/commit/0976d423746d847686edffc4862517ce53384ac4))

## [2.34.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.34.0...kyde-v2.34.1) (2026-12-29)


### Bug Fixes

* **terminal:** copy Claude's replies as written, without quote bars or broken lines ([#334](https://github.com/kyle-ssg/kyde/issues/334)) ([2c10166](https://github.com/kyle-ssg/kyde/commit/2c10166a0ee5be9939d62b21df13a4515093ca18))

## [2.34.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.33.0...kyde-v2.34.0) (2026-12-22)


### Features

* **agents:** Action comments reviews its changes, pushes them and replies ([#331](https://github.com/kyle-ssg/kyde/issues/331)) ([3b2d69c](https://github.com/kyle-ssg/kyde/commit/3b2d69cecd6427eb731409dd3662e9b6172f0a5a))

## [2.33.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.32.0...kyde-v2.33.0) (2026-12-18)


### Features

* **agents:** merge your approved pull requests from the Clean Up window ([#328](https://github.com/kyle-ssg/kyde/issues/328)) ([a207e83](https://github.com/kyle-ssg/kyde/commit/a207e8330a80613433d72f71bac435e830f93435))

## [2.32.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.31.0...kyde-v2.32.0) (2026-12-17)


### Features

* **agents:** a project left unticked on Something new stays unticked ([#323](https://github.com/kyle-ssg/kyde/issues/323)) ([40eb9a4](https://github.com/kyle-ssg/kyde/commit/40eb9a4d2448c9aba5b03109cc0d8ce8cc2cce1a))
* **agents:** a review GitHub won't take retries, and says so if it never posts ([#325](https://github.com/kyle-ssg/kyde/issues/325)) ([b03ace3](https://github.com/kyle-ssg/kyde/commit/b03ace311e58220fa59acc222b82074b4e7a90a8))
* **agents:** name the open PR a worktree is waiting on ([#326](https://github.com/kyle-ssg/kyde/issues/326)) ([403fdfc](https://github.com/kyle-ssg/kyde/commit/403fdfcfbfb778cc4985d5cf0eb6246ab42fc9cd))


### Bug Fixes

* **agents:** a watched PR's new commits get re-reviewed once its review is done ([#327](https://github.com/kyle-ssg/kyde/issues/327)) ([08d6f19](https://github.com/kyle-ssg/kyde/commit/08d6f196e18db6ed51bf7aff4a6f0fed463bceef))

## [2.31.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.30.0...kyde-v2.31.0) (2026-12-15)


### Features

* **agents:** reviews act on what they find once they're sure ([#321](https://github.com/kyle-ssg/kyde/issues/321)) ([0d1ab88](https://github.com/kyle-ssg/kyde/commit/0d1ab8881ddff665fcb22419280a6412d8776b66))


### Bug Fixes

* **agents:** a review counts as handed over only once its agent starts ([#320](https://github.com/kyle-ssg/kyde/issues/320)) ([f312231](https://github.com/kyle-ssg/kyde/commit/f3122316d331ada078116799358f22493c226888))

## [2.30.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.29.0...kyde-v2.30.0) (2026-12-14)


### Features

* **agents:** a watched project shows what watching did ([#317](https://github.com/kyle-ssg/kyde/issues/317)) ([21fc6c4](https://github.com/kyle-ssg/kyde/commit/21fc6c45bce61ad16fbfb40da52281c73a819896))


### Bug Fixes

* **agents:** find a renamed repo's pull requests, and act on comments in the conversation ([#318](https://github.com/kyle-ssg/kyde/issues/318)) ([8ea2316](https://github.com/kyle-ssg/kyde/commit/8ea23160d1f9f358878cd711c348b50c08d743a8))

## [2.29.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.28.0...kyde-v2.29.0) (2026-12-13)


### Features

* **agents:** watch pull requests, and a Something new screen to manage them ([#312](https://github.com/kyle-ssg/kyde/issues/312)) ([8a6e888](https://github.com/kyle-ssg/kyde/commit/8a6e8884e2ad023ebdc1511668a5c9eb4dd16ca5))

## [2.28.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.27.1...kyde-v2.28.0) (2026-12-13)


### Features

* **agents:** PRs people ask you to review join the Pull Requests button ([#313](https://github.com/kyle-ssg/kyde/issues/313)) ([23b01d4](https://github.com/kyle-ssg/kyde/commit/23b01d4ee5a420c93a260ccabd4c7d35db279e4d))
* **agents:** show how much of your Claude week Kyde's own calls use ([#314](https://github.com/kyle-ssg/kyde/issues/314)) ([c812ae3](https://github.com/kyle-ssg/kyde/commit/c812ae32eef37ac51b4b4d1945ad4870d6e70afb))

## [2.27.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.27.0...kyde-v2.27.1) (2026-12-11)


### Bug Fixes

* **agents:** the bulk PR button reads the PRs again when clicked ([#310](https://github.com/kyle-ssg/kyde/issues/310)) ([e02cbf4](https://github.com/kyle-ssg/kyde/commit/e02cbf4d1e1c6a26efbec9108186ad2b77215ea8))

## [2.27.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.26.0...kyde-v2.27.0) (2026-12-11)


### Features

* **agents:** the bulk PR button sits outside the tabs, its window grouped by project ([#308](https://github.com/kyle-ssg/kyde/issues/308)) ([bb26ee6](https://github.com/kyle-ssg/kyde/commit/bb26ee603c816c806160c8afbdc894728d279137))

## [2.26.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.25.5...kyde-v2.26.0) (2026-12-10)


### Features

* **agents:** one button on Pull Requests hands every PR with something new to an agent ([#306](https://github.com/kyle-ssg/kyde/issues/306)) ([e599491](https://github.com/kyle-ssg/kyde/commit/e5994919ca7f1da2ab62994ceaf74d96ad33ef3a))


### Bug Fixes

* **agents:** a project's own checkout goes back to the latest main once its last tab closes ([#305](https://github.com/kyle-ssg/kyde/issues/305)) ([8485481](https://github.com/kyle-ssg/kyde/commit/8485481d646e116282ede08c6e20eaaabaaded7e))

## [2.25.5](https://github.com/kyle-ssg/kyde/compare/kyde-v2.25.4...kyde-v2.25.5) (2026-12-08)


### Bug Fixes

* **agents:** an idle agent's own output doesn't un-finish its tab, and a merge is marked sooner ([#302](https://github.com/kyle-ssg/kyde/issues/302)) ([17f8c37](https://github.com/kyle-ssg/kyde/commit/17f8c37a89f23d308141037a429188c47a1675c5))
* **agents:** the AI check knows a background task woke the agent after its answer ([#303](https://github.com/kyle-ssg/kyde/issues/303)) ([299436d](https://github.com/kyle-ssg/kyde/commit/299436df5de1858654a537a49747ddcaf3ab24d3))

## [2.25.4](https://github.com/kyle-ssg/kyde/compare/kyde-v2.25.3...kyde-v2.25.4) (2026-12-08)


### Bug Fixes

* **agents:** the tab badges sit after the name in release builds, and load up front ([#300](https://github.com/kyle-ssg/kyde/issues/300)) ([eafd2d9](https://github.com/kyle-ssg/kyde/commit/eafd2d923131a9db660ea6e0eda5cfeb6a0ff704))

## [2.25.3](https://github.com/kyle-ssg/kyde/compare/kyde-v2.25.2...kyde-v2.25.3) (2026-12-08)


### Bug Fixes

* **agents:** changes main already has aren't work, and don't block the sync ([#297](https://github.com/kyle-ssg/kyde/issues/297)) ([c3575e9](https://github.com/kyle-ssg/kyde/commit/c3575e930eeaa716a52209a4831165e5c4c8f1ce))
* **macos:** the Agents sidebar's tab badges centre their counts, smaller ([#298](https://github.com/kyle-ssg/kyde/issues/298)) ([27afbba](https://github.com/kyle-ssg/kyde/commit/27afbbac53c2ea898ef04d85950abd6f81167891))

## [2.25.2](https://github.com/kyle-ssg/kyde/compare/kyde-v2.25.1...kyde-v2.25.2) (2026-12-08)


### Bug Fixes

* **agents:** mark a project's own checkout once its PR is merged ([#291](https://github.com/kyle-ssg/kyde/issues/291)) ([a6e13c3](https://github.com/kyle-ssg/kyde/commit/a6e13c399c30f8d1a85caac0b84e3d136c92751a))
* **agents:** the context panel finds a task whose first prompt carries a screenshot ([#292](https://github.com/kyle-ssg/kyde/issues/292)) ([2aff563](https://github.com/kyle-ssg/kyde/commit/2aff563ad78d2ddf656e0954248995cf83e3da86))
* **agents:** the context panel heads the worktree's branch BRANCH ([#293](https://github.com/kyle-ssg/kyde/issues/293)) ([a31f461](https://github.com/kyle-ssg/kyde/commit/a31f46149e6fe27fd797ce963a70dc3ae3a2d2ad))

## [2.25.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.25.0...kyde-v2.25.1) (2026-12-07)


### Bug Fixes

* **macos:** the Agents sidebar's tab counts are badges again ([#289](https://github.com/kyle-ssg/kyde/issues/289)) ([9f4d06b](https://github.com/kyle-ssg/kyde/commit/9f4d06b87478d1b8697e4214b1b41065e73a73e2))

## [2.25.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.24.0...kyde-v2.25.0) (2026-12-07)


### Features

* **agents:** a continued cloud session stays in the Claude app ([#282](https://github.com/kyle-ssg/kyde/issues/282)) ([2f614ac](https://github.com/kyle-ssg/kyde/commit/2f614acef6ddd8e7763df786ab9bf9c002dfe938)), closes [#277](https://github.com/kyle-ssg/kyde/issues/277)
* **macos:** the Agents sidebar's tabs are the system's segmented control ([#284](https://github.com/kyle-ssg/kyde/issues/284)) ([1714275](https://github.com/kyle-ssg/kyde/commit/171427508a3effa9e1fd653c06f067e6463daae1)), closes [#280](https://github.com/kyle-ssg/kyde/issues/280)


### Bug Fixes

* **agents:** Clean Up ticks a worktree whose folder is already gone ([#285](https://github.com/kyle-ssg/kyde/issues/285)) ([4724819](https://github.com/kyle-ssg/kyde/commit/47248191c2f7065c9a71d03b094372ec75d48a2b))
* **agents:** the AI check counts an answered question as done ([#287](https://github.com/kyle-ssg/kyde/issues/287)) ([8dec3a8](https://github.com/kyle-ssg/kyde/commit/8dec3a887d12c7929ba4c87c8cacc5fd5d518062))
* **terminal:** ⌘-click takes a file path with spaces in its name whole ([#281](https://github.com/kyle-ssg/kyde/issues/281)) ([d6b2c98](https://github.com/kyle-ssg/kyde/commit/d6b2c98e94136da227e22d7682d3b277dd067e72)), closes [#278](https://github.com/kyle-ssg/kyde/issues/278)

## [2.24.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.23.0...kyde-v2.24.0) (2026-12-01)


### Features

* **macos:** a native look — the system's sidebar, colours and font ([#275](https://github.com/kyle-ssg/kyde/issues/275)) ([ad9c94e](https://github.com/kyle-ssg/kyde/commit/ad9c94e9d17ce808fe66ac1f7e5996c3f22b2b2d))


### Bug Fixes

* **preview:** a tall image opens with the whole picture in view ([#274](https://github.com/kyle-ssg/kyde/issues/274)) ([cd1dbd0](https://github.com/kyle-ssg/kyde/commit/cd1dbd0de6be9b19d6ed6eb9b30f3610f56a4178))
* **terminal:** ⌘-click takes a file path broken short of the edge whole ([#272](https://github.com/kyle-ssg/kyde/issues/272)) ([e1dc0b0](https://github.com/kyle-ssg/kyde/commit/e1dc0b0137efb4092009343ec8a471849a847cb2))

## [2.23.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.22.0...kyde-v2.23.0) (2026-12-01)


### Features

* **agents:** ⌘K clears a Claude tab's text, ⌘⌥K sends /clear ([#267](https://github.com/kyle-ssg/kyde/issues/267)) ([3fde14d](https://github.com/kyle-ssg/kyde/commit/3fde14de4ca353a809f8ffd4e16c35f2e05d5d32))


### Bug Fixes

* **agents:** a merged branch stays finished after main moves on ([#271](https://github.com/kyle-ssg/kyde/issues/271)) ([f8a9418](https://github.com/kyle-ssg/kyde/commit/f8a9418b7ca41b7131a0f28f6a696465aa7584a3))
* **agents:** AI checks can't run tools or a shared temp folder's hooks ([#256](https://github.com/kyle-ssg/kyde/issues/256)) ([5017fc6](https://github.com/kyle-ssg/kyde/commit/5017fc67a868974ac43796a4f1c80dc197021cd2))
* **agents:** an answered permission prompt shows working, not needs input ([#268](https://github.com/kyle-ssg/kyde/issues/268)) ([ca722c8](https://github.com/kyle-ssg/kyde/commit/ca722c8962e537186c8e70b65bd8afd905f3dcb1))
* **agents:** keep the agents folder to yourself ([#258](https://github.com/kyle-ssg/kyde/issues/258)) ([a9f5a2b](https://github.com/kyle-ssg/kyde/commit/a9f5a2bdbb53cb43e02a880ab334fd12ae2425be))
* **agents:** type a prompt only where an agent holds the terminal ([#257](https://github.com/kyle-ssg/kyde/issues/257)) ([bcd25c0](https://github.com/kyle-ssg/kyde/commit/bcd25c0e86f54a8d0b6a543ca89f6a9ea3a10ca9))
* **browse:** copying a folder keeps its symlinks as links ([#261](https://github.com/kyle-ssg/kyde/issues/261)) ([804e4be](https://github.com/kyle-ssg/kyde/commit/804e4be3a7f2c20ab8c22e3a5315db524f215981))
* **browse:** only ever read a project's regular files ([#262](https://github.com/kyle-ssg/kyde/issues/262)) ([a79e441](https://github.com/kyle-ssg/kyde/commit/a79e441b28c8821c5c1bceb7525cad6cbe95037e))
* **instance:** never hand a launch to a socket somebody else owns ([#259](https://github.com/kyle-ssg/kyde/issues/259)) ([62e0af4](https://github.com/kyle-ssg/kyde/commit/62e0af4b20b4439c7a44f575da4da9cdc4b5c111))
* **preview:** an image opens with the whole picture in view, and can be zoomed ([#270](https://github.com/kyle-ssg/kyde/issues/270)) ([d44551e](https://github.com/kyle-ssg/kyde/commit/d44551e7daa7911e2d643db2b5b1e15ed7091d30))
* **preview:** refuse an image too big to decode before it's decoded ([#263](https://github.com/kyle-ssg/kyde/issues/263)) ([4b05464](https://github.com/kyle-ssg/kyde/commit/4b05464cc0c912d3ecb20e9abbcb6ff97d3d12ed))

## [2.22.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.21.1...kyde-v2.22.0) (2026-11-27)


### Features

* **agents:** restart a session with `ky agent restart` ([#252](https://github.com/kyle-ssg/kyde/issues/252)) ([994c2ed](https://github.com/kyle-ssg/kyde/commit/994c2ed3981fbb504178b590db5fb65a2b5ede8b))


### Bug Fixes

* **agents:** Clean Up ticks a merged worktree whose agent is done but unopened ([#253](https://github.com/kyle-ssg/kyde/issues/253)) ([fc8b0a3](https://github.com/kyle-ssg/kyde/commit/fc8b0a3e14bdf8751af3de77be2eb82f56a87d03))
* **agents:** keep a worktree a background agent uses out of the cleanup ([#251](https://github.com/kyle-ssg/kyde/issues/251)) ([994c2ed](https://github.com/kyle-ssg/kyde/commit/994c2ed3981fbb504178b590db5fb65a2b5ede8b))

## [2.21.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.21.0...kyde-v2.21.1) (2026-11-25)


### Bug Fixes

* **agents:** a checkout row with no session in it shows only its name ([#250](https://github.com/kyle-ssg/kyde/issues/250)) ([d0122cd](https://github.com/kyle-ssg/kyde/commit/d0122cdf08c61f8b5b3f1e62bfd85b72d72e03d6))
* **agents:** AI checks no longer read Claude's suggested prompt as yours ([#247](https://github.com/kyle-ssg/kyde/issues/247)) ([a8e4e8b](https://github.com/kyle-ssg/kyde/commit/a8e4e8bad3730e5e7c8cd5aead7cf0b29f064e69))
* **agents:** mark the tab on screen as finished too ([#249](https://github.com/kyle-ssg/kyde/issues/249)) ([8042e78](https://github.com/kyle-ssg/kyde/commit/8042e781024b35317bd7809045129912dde066fd))

## [2.21.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.20.0...kyde-v2.21.0) (2026-11-23)


### Features

* **agents:** mark a worktree whose PR is merged as safe to close ([#241](https://github.com/kyle-ssg/kyde/issues/241)) ([88a613a](https://github.com/kyle-ssg/kyde/commit/88a613ac625e87b985378b0250db31dc0e9ad67a))
* **agents:** model switcher and AI-picked quick actions on agent tabs ([#245](https://github.com/kyle-ssg/kyde/issues/245)) ([da90d3d](https://github.com/kyle-ssg/kyde/commit/da90d3dba9c00c7f72b28d9ab919b93db89acde4))
* **agents:** move a session to another project with `ky agent move` ([#246](https://github.com/kyle-ssg/kyde/issues/246)) ([eee6c5a](https://github.com/kyle-ssg/kyde/commit/eee6c5a7b335aff10cd06f8625c2aada93b81256))


### Bug Fixes

* **agents:** a row whose sessions you closed stays closed when opened ([#240](https://github.com/kyle-ssg/kyde/issues/240)) ([9393d8d](https://github.com/kyle-ssg/kyde/commit/9393d8d7fb652bc35f6ea13bf6895f30299e3f8d))
* **agents:** Clean Up ticks a merged worktree whose agent is at its prompt ([#244](https://github.com/kyle-ssg/kyde/issues/244)) ([31f8d22](https://github.com/kyle-ssg/kyde/commit/31f8d229afbd157f7af8fc99e54c728c80ec3b69))
* **agents:** judge a branch's CI icon by its tip commit ([#243](https://github.com/kyle-ssg/kyde/issues/243)) ([7cf3bdd](https://github.com/kyle-ssg/kyde/commit/7cf3bddc3b3cc792a9585d268d6cd76e3d6219d7))

## [2.20.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.19.1...kyde-v2.20.0) (2026-11-18)


### Features

* **agents:** close a worktree's sessions from its sidebar row ([8f0c3c3](https://github.com/kyle-ssg/kyde/commit/8f0c3c3d80351d5e65abc7539b9aace8114fa464))
* **agents:** continue a claude.ai/code cloud session from the ⊕ menu ([#234](https://github.com/kyle-ssg/kyde/issues/234)) ([6394be0](https://github.com/kyle-ssg/kyde/commit/6394be052726dc7993305a7a0fa62ca1eaece857)), closes [#227](https://github.com/kyle-ssg/kyde/issues/227)
* **history:** right-click a file → Git History, following renames ([#233](https://github.com/kyle-ssg/kyde/issues/233)) ([ea0ad4a](https://github.com/kyle-ssg/kyde/commit/ea0ad4a54145f699f676bfe666ee6051138d32af)), closes [#226](https://github.com/kyle-ssg/kyde/issues/226)


### Bug Fixes

* **agents:** a tab that falls behind reattaches instead of freezing ([#238](https://github.com/kyle-ssg/kyde/issues/238)) ([9ceefda](https://github.com/kyle-ssg/kyde/commit/9ceefdaf5844873d62ec325bf56c7fbe02e405d4))
* **agents:** Clean Up doesn't tick a worktree whose agent isn't finished ([#239](https://github.com/kyle-ssg/kyde/issues/239)) ([89e4ed1](https://github.com/kyle-ssg/kyde/commit/89e4ed198e28e74289a1e8bf4b0a7e1c61f3734a))
* **agents:** drop control characters from every seed prompt ([#221](https://github.com/kyle-ssg/kyde/issues/221)) ([e334a71](https://github.com/kyle-ssg/kyde/commit/e334a71ab48d030cb7cd3c7ae95e45fc7b834e8c))
* **agents:** judge a tab by its own session, not its folder's newest ([#237](https://github.com/kyle-ssg/kyde/issues/237)) ([a99204f](https://github.com/kyle-ssg/kyde/commit/a99204ff991f82f391fc1d8d36f80c811d6a182c))
* **agents:** release idle agents at launch instead of reattaching to them ([#232](https://github.com/kyle-ssg/kyde/issues/232)) ([8f0c3c3](https://github.com/kyle-ssg/kyde/commit/8f0c3c3d80351d5e65abc7539b9aace8114fa464))
* **agents:** show CI runs awaiting approval as pending, not failed ([#236](https://github.com/kyle-ssg/kyde/issues/236)) ([02a7ed2](https://github.com/kyle-ssg/kyde/commit/02a7ed20728a69acac906ada3ddaf28499f749ad))
* **agents:** start an agent handed a long one-paragraph prompt ([#235](https://github.com/kyle-ssg/kyde/issues/235)) ([47e3fac](https://github.com/kyle-ssg/kyde/commit/47e3facce4a3192c5dae6b2e33c6164bb5ffa695))
* **agents:** typing replaces a rename field's preselected name ([#231](https://github.com/kyle-ssg/kyde/issues/231)) ([5fe050b](https://github.com/kyle-ssg/kyde/commit/5fe050b1ff41c6a77b7a00a52cdf7df1087a61c7))
* **deps:** bump libz-sys to 1.1.33 for RUSTSEC-2026-0544 ([#225](https://github.com/kyle-ssg/kyde/issues/225)) ([6e140f3](https://github.com/kyle-ssg/kyde/commit/6e140f3ebf10b39e7277405b2a1db22edeb35a1a))
* **git:** don't let a branch name become a push or pull option ([#224](https://github.com/kyle-ssg/kyde/issues/224)) ([ba97ad6](https://github.com/kyle-ssg/kyde/commit/ba97ad6e0d3819553dd5b4e389e9086eae224126))
* **git:** never save through a symlink that leaves the repo ([#223](https://github.com/kyle-ssg/kyde/issues/223)) ([a625a59](https://github.com/kyle-ssg/kyde/commit/a625a59faa2a45dfd2de68c0f6e9287ad73038f6))
* **terminal:** stop pasted text and program links from running commands ([#222](https://github.com/kyle-ssg/kyde/issues/222)) ([9c8a1df](https://github.com/kyle-ssg/kyde/commit/9c8a1df5b710247ad0955415df99a3f2ee228a86))
* **update:** refuse an update not signed by Kyde's developer ([#220](https://github.com/kyle-ssg/kyde/issues/220)) ([f205a55](https://github.com/kyle-ssg/kyde/commit/f205a55d58a51dbd37753e942cb69b3345be7525))

## [2.19.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.19.0...kyde-v2.19.1) (2026-11-17)


### Bug Fixes

* **agents:** resume a worktree's sessions when it's opened, not all at launch ([#217](https://github.com/kyle-ssg/kyde/issues/217)) ([cbb5c91](https://github.com/kyle-ssg/kyde/commit/cbb5c9110189153f33a51e0606b9ed71f80a74b7))

## [2.19.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.18.1...kyde-v2.19.0) (2026-11-16)


### Features

* **agents:** dim sidebar worktrees with no session open ([7dbe27e](https://github.com/kyle-ssg/kyde/commit/7dbe27eded84774c4b0994cd160872a1126a1ab1))
* **browse:** Save As… and Reveal in Finder for the open file ([#208](https://github.com/kyle-ssg/kyde/issues/208)) ([f9fee08](https://github.com/kyle-ssg/kyde/commit/f9fee0863643337a5f77ca51dc1a53321882ece5))
* **editor:** Reformat Code pretty-prints JSON files ([#210](https://github.com/kyle-ssg/kyde/issues/210)) ([da390b8](https://github.com/kyle-ssg/kyde/commit/da390b8849ada0f454af7f57a168ad08f4e1c057))


### Bug Fixes

* **agents:** build without the terminal feature again ([#211](https://github.com/kyle-ssg/kyde/issues/211)) ([5fc7f0e](https://github.com/kyle-ssg/kyde/commit/5fc7f0e208d15b2ab5c0ed63d3103275d33b9074))
* **agents:** end agents with nothing to finish once Kyde is closed ([#214](https://github.com/kyle-ssg/kyde/issues/214)) ([7dbe27e](https://github.com/kyle-ssg/kyde/commit/7dbe27eded84774c4b0994cd160872a1126a1ab1))
* **find:** Tab moves between the Find and Replace boxes ([#209](https://github.com/kyle-ssg/kyde/issues/209)) ([83e7c78](https://github.com/kyle-ssg/kyde/commit/83e7c78c465a6e6f3917c4e8f08d0b47ea623e1f))

## [2.18.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.18.0...kyde-v2.18.1) (2026-11-16)


### Bug Fixes

* **agents:** no chime when a background task wakes a finished agent ([#207](https://github.com/kyle-ssg/kyde/issues/207)) ([a21cd14](https://github.com/kyle-ssg/kyde/commit/a21cd141861818e43b2c96a2e012340d5021720b))
* **update:** only offer an update once this platform's build is attached ([#205](https://github.com/kyle-ssg/kyde/issues/205)) ([3efef3a](https://github.com/kyle-ssg/kyde/commit/3efef3ab4ccef2daaa61b68540cacdefc37ef318))

## [2.18.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.17.0...kyde-v2.18.0) (2026-11-13)


### Features

* **agents:** each worktree row shows its branch's CI ([#201](https://github.com/kyle-ssg/kyde/issues/201)) ([c5db3e2](https://github.com/kyle-ssg/kyde/commit/c5db3e280956ceb5658775884fccbda0364ff5aa))


### Bug Fixes

* **agents:** removing a finished worktree doesn't ask first ([#204](https://github.com/kyle-ssg/kyde/issues/204)) ([c9b0b80](https://github.com/kyle-ssg/kyde/commit/c9b0b80cca69fdc981cbb8f88f26f1cf2caa7969))
* **agents:** tab titles shorten before tabs go behind the ▾ ([#203](https://github.com/kyle-ssg/kyde/issues/203)) ([ebe1edb](https://github.com/kyle-ssg/kyde/commit/ebe1edb019cc6affc095327d3dc2fd5d230e9f9a))
* **terminal:** ⌘-click takes a URL wrapped onto more rows whole ([#200](https://github.com/kyle-ssg/kyde/issues/200)) ([23aa7fc](https://github.com/kyle-ssg/kyde/commit/23aa7fcee46fcea5667f29d51dccd3d1402847c9))

## [2.17.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.16.0...kyde-v2.17.0) (2026-11-12)


### Features

* **agents:** find in this tab, this worktree or every worktree ([#199](https://github.com/kyle-ssg/kyde/issues/199)) ([7cc2ab2](https://github.com/kyle-ssg/kyde/commit/7cc2ab251f1c478b32bedf50b1eba2ee31b77804))


### Bug Fixes

* **agents:** the sidebar's ⊕ row lights across its whole width ([#197](https://github.com/kyle-ssg/kyde/issues/197)) ([85a4d62](https://github.com/kyle-ssg/kyde/commit/85a4d627b590e53b6bf34b94e107e7a2a3ede7ca))

## [2.16.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.15.1...kyde-v2.16.0) (2026-11-12)


### Features

* **agents:** fold Add project / New group into a ⊕ menu ([#192](https://github.com/kyle-ssg/kyde/issues/192)) ([49f53a0](https://github.com/kyle-ssg/kyde/commit/49f53a03382814c11b1645ff43c6d7045826a390))
* **agents:** Issues / PRs / CI on a worktree's right-click menu ([#191](https://github.com/kyle-ssg/kyde/issues/191)) ([7a78611](https://github.com/kyle-ssg/kyde/commit/7a78611ffa717e38a98e8df41b6f67c65ee26a54))


### Bug Fixes

* **agents:** closing a tab ends everything its agent started ([#196](https://github.com/kyle-ssg/kyde/issues/196)) ([76e5422](https://github.com/kyle-ssg/kyde/commit/76e54222dc5055c1bd27e3bdc241a15936a4cd90))
* **agents:** tabs that don't fit the strip go behind a ▾ menu ([#194](https://github.com/kyle-ssg/kyde/issues/194)) ([c9727bd](https://github.com/kyle-ssg/kyde/commit/c9727bd7bc1a0eec0e122dd77fcdd858f13044ee))
* **terminal:** the prompt pill steps back through your prompts ([#195](https://github.com/kyle-ssg/kyde/issues/195)) ([0e1c612](https://github.com/kyle-ssg/kyde/commit/0e1c612c778a2d9d055f9bf9cb9af28e3b36554c))

## [2.15.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.15.0...kyde-v2.15.1) (2026-11-12)


### Bug Fixes

* **agents:** tell `ky agent new` agents how to move worktrees ([#189](https://github.com/kyle-ssg/kyde/issues/189)) ([286d6d1](https://github.com/kyle-ssg/kyde/commit/286d6d176f08271b7e96ee31bf43a30f23766cd7))

## [2.15.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.14.1...kyde-v2.15.0) (2026-11-11)


### Features

* **agents:** group sidebar projects into foldable, draggable groups ([#187](https://github.com/kyle-ssg/kyde/issues/187)) ([478acf9](https://github.com/kyle-ssg/kyde/commit/478acf9fb8ef4276925a47956cf629c8a03b8f44))
* **agents:** jump from a project to its issues, PRs and CI ([#186](https://github.com/kyle-ssg/kyde/issues/186)) ([0975540](https://github.com/kyle-ssg/kyde/commit/09755402485e26a025b09399515f14b1b13e3b3d))
* **agents:** pin Scratch to the bottom of the sidebar ([#188](https://github.com/kyle-ssg/kyde/issues/188)) ([1ebe903](https://github.com/kyle-ssg/kyde/commit/1ebe90310ba6428cd33ab9f34711f9a7bfed2a44))
* **agents:** pin worktrees, tab close menu, and a close confirmation ([#181](https://github.com/kyle-ssg/kyde/issues/181)) ([479398d](https://github.com/kyle-ssg/kyde/commit/479398d0aec635f26e5c76b440c5cbf68e3f322e))
* drag editor and agent tabs to reorder them ([#185](https://github.com/kyle-ssg/kyde/issues/185)) ([966c769](https://github.com/kyle-ssg/kyde/commit/966c7694a69de24c831859dd392a5bfd9574a65d))


### Bug Fixes

* **agents:** round the corners of the agent panel ([#180](https://github.com/kyle-ssg/kyde/issues/180)) ([d891ee8](https://github.com/kyle-ssg/kyde/commit/d891ee8a0a59013c72401c031d1a8ed5e9e80377))
* **agents:** scroll the tab strip when its tabs outgrow the pane ([#184](https://github.com/kyle-ssg/kyde/issues/184)) ([c9226fc](https://github.com/kyle-ssg/kyde/commit/c9226fc967c40fa00e0958e86920fd89dc57c82b))
* **agents:** tell an agent how to leave a worktree it entered before the next one ([#183](https://github.com/kyle-ssg/kyde/issues/183)) ([e6635a5](https://github.com/kyle-ssg/kyde/commit/e6635a5cade4d6f4db2637f822a32a08e8ee4602))

## [2.14.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.14.0...kyde-v2.14.1) (2026-11-10)


### Bug Fixes

* **agents:** start a seeded agent on a clean terminal ([#178](https://github.com/kyle-ssg/kyde/issues/178)) ([e733f48](https://github.com/kyle-ssg/kyde/commit/e733f48c5666714d5b417cdc311e4b404c4b8aaa))

## [2.14.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.13.0...kyde-v2.14.0) (2026-11-09)


### Features

* **agents:** Agents first, and one active worktree across every view ([#175](https://github.com/kyle-ssg/kyde/issues/175)) ([53d02bf](https://github.com/kyle-ssg/kyde/commit/53d02bfc664cd70b0dea112cfd426b2a55f3a0d4))
* **agents:** CI tab — GitHub Actions runs, retry failed ones, see why they failed ([#171](https://github.com/kyle-ssg/kyde/issues/171)) ([4254a8f](https://github.com/kyle-ssg/kyde/commit/4254a8fbb4ef0d5f1f9c6a9e1464d068db234416))
* **update:** recheck for a new release on window focus once 15 min stale ([#173](https://github.com/kyle-ssg/kyde/issues/173)) ([a2bfdcb](https://github.com/kyle-ssg/kyde/commit/a2bfdcbd823d854dedcbd563de089e5ea5a27d44))


### Bug Fixes

* **agents:** hand work in another project to a new agent there ([#174](https://github.com/kyle-ssg/kyde/issues/174)) ([095bf34](https://github.com/kyle-ssg/kyde/commit/095bf34c21082016d6f1f0303e4adb5c921eea2b))

## [2.13.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.12.1...kyde-v2.13.0) (2026-11-08)


### Features

* **terminal:** URLs and file paths are links — ⌘-click opens them ([#170](https://github.com/kyle-ssg/kyde/issues/170)) ([84d7feb](https://github.com/kyle-ssg/kyde/commit/84d7feb820d6ab3b15441bb3524c5934dd1ef369))


### Bug Fixes

* **agents:** a bot's PR comment has no Action comment button ([#167](https://github.com/kyle-ssg/kyde/issues/167)) ([c895509](https://github.com/kyle-ssg/kyde/commit/c8955091bf22ffa856fc19c5533fa9be23c5c6d6))
* **agents:** Claude Code's own helpers no longer show as background agent tabs ([#169](https://github.com/kyle-ssg/kyde/issues/169)) ([deda788](https://github.com/kyle-ssg/kyde/commit/deda788355ef7801821edf62c326ced9fb556d0f))
* **agents:** cleanup closes finished background agent tabs ([#163](https://github.com/kyle-ssg/kyde/issues/163)) ([#165](https://github.com/kyle-ssg/kyde/issues/165)) ([6c13b68](https://github.com/kyle-ssg/kyde/commit/6c13b680517544634400f6ecb183d536af77a0fa))
* **agents:** issue agents start on the fix, and shells get a UTF-8 locale ([#166](https://github.com/kyle-ssg/kyde/issues/166)) ([c429f04](https://github.com/kyle-ssg/kyde/commit/c429f043c5079812df2ca68a2ad222cd7146684f))
* **ui:** Enter confirms the Remove Worktree and Push windows ([#164](https://github.com/kyle-ssg/kyde/issues/164)) ([97aca78](https://github.com/kyle-ssg/kyde/commit/97aca788512d1dd561d2e5486f4d5944233ad023)), closes [#162](https://github.com/kyle-ssg/kyde/issues/162)

## [2.12.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.12.0...kyde-v2.12.1) (2026-11-04)


### Bug Fixes

* **agents:** Action comment buttons are standard blue buttons ([#159](https://github.com/kyle-ssg/kyde/issues/159)) ([4552b96](https://github.com/kyle-ssg/kyde/commit/4552b96422fb6acee6024d6e7f4adfed89758713))
* **ui:** a click outside an open dropdown closes it ([#160](https://github.com/kyle-ssg/kyde/issues/160)) ([3255ddc](https://github.com/kyle-ssg/kyde/commit/3255ddc40678c706e66652f69fc30a52855f529f))

## [2.12.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.11.1...kyde-v2.12.0) (2026-11-04)


### Features

* **agents:** hand a PR's review comments to an agent from its pull request view ([#154](https://github.com/kyle-ssg/kyde/issues/154)) ([48b9d62](https://github.com/kyle-ssg/kyde/commit/48b9d62e503e52d4426c8657a477497c2e4c7236))
* **agents:** Scratch — ad-hoc agent tabs, each in a throwaway folder of its own ([#157](https://github.com/kyle-ssg/kyde/issues/157)) ([47cb583](https://github.com/kyle-ssg/kyde/commit/47cb583c1e3b0cf78d64b2c583f3615bbc9fe7d7))


### Bug Fixes

* **agents:** a background agent's tab follows it, beside its live work ([#156](https://github.com/kyle-ssg/kyde/issues/156)) ([60aadb3](https://github.com/kyle-ssg/kyde/commit/60aadb3efc6f0fa5c0c94fb1c657cd55b3e2bd4c))
* **terminal:** resizing the window no longer scrambles an agent's text ([#153](https://github.com/kyle-ssg/kyde/issues/153)) ([cf43c47](https://github.com/kyle-ssg/kyde/commit/cf43c47d61d78967d14c2f6a90e8568c770916f3))

## [2.11.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.11.0...kyde-v2.11.1) (2026-11-02)


### Bug Fixes

* **agents:** a new worktree no longer shows up twice in the sidebar ([#144](https://github.com/kyle-ssg/kyde/issues/144)) ([d52ba6f](https://github.com/kyle-ssg/kyde/commit/d52ba6f996b94b1288fb81e9ec207f06a3c7fc18))
* **agents:** an agent's tab follows it into the worktree it edits, with no blank agent there ([#146](https://github.com/kyle-ssg/kyde/issues/146)) ([bf1ce5a](https://github.com/kyle-ssg/kyde/commit/bf1ce5a26f7706876d2bb4cd4c453b386c513285))

## [2.11.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.10.0...kyde-v2.11.0) (2026-11-02)


### Features

* **agents:** approve and merge pull requests from the PR page ([#140](https://github.com/kyle-ssg/kyde/issues/140)) ([3807b8f](https://github.com/kyle-ssg/kyde/commit/3807b8f8c2fb54ac597763e06bd31f7dd1bfa254))


### Bug Fixes

* a folder full of untracked files no longer freezes Kyde or eats all its memory ([#139](https://github.com/kyle-ssg/kyde/issues/139)) ([5f4860e](https://github.com/kyle-ssg/kyde/commit/5f4860e15f4c7ee08884dbf87258e3434fdd2b2a))
* **agents:** agent tabs draw at the panel's width without a window resize ([#143](https://github.com/kyle-ssg/kyde/issues/143)) ([76de8d2](https://github.com/kyle-ssg/kyde/commit/76de8d234776640f94913fa0f3acec86414b269a))

## [2.10.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.9.1...kyde-v2.10.0) (2026-11-01)


### Features

* **linux:** Match desktop with your terminal's look and your desktop's text, a File / View / Help menu bar, file drops on the terminal, and an AppImage for glibc 2.35+ ([#131](https://github.com/kyle-ssg/kyde/issues/131)) ([4dd3c17](https://github.com/kyle-ssg/kyde/commit/4dd3c17f6a0d8fbed0f1e6319e2c2a33eca99480))
* local builds show the Ky logo upside down ([#132](https://github.com/kyle-ssg/kyde/issues/132)) ([93f3922](https://github.com/kyle-ssg/kyde/commit/93f392235094b166bd55246f2c4e51d15e208156))


### Bug Fixes

* **agents:** Issues and Pull Requests find gh when Kyde is opened from the Dock ([#134](https://github.com/kyle-ssg/kyde/issues/134)) ([9c30353](https://github.com/kyle-ssg/kyde/commit/9c303530a2238d45fa6f03d3ec183b4968efca68))
* release-please skips the vendored cosmic-text, and dropped paths stay quoted in fish ([#135](https://github.com/kyle-ssg/kyde/issues/135)) ([35c50b9](https://github.com/kyle-ssg/kyde/commit/35c50b9e53b079053623393e554336110697cee9))

## [2.9.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.9.0...kyde-v2.9.1) (2026-11-01)


### Bug Fixes

* **agents:** every agent tab learns EnterWorktree moves it, a shell cd doesn't ([#129](https://github.com/kyle-ssg/kyde/issues/129)) ([17f57d3](https://github.com/kyle-ssg/kyde/commit/17f57d377ba10c2bf01dc8462b4ce4d9acb1969d))

## [2.9.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.8.0...kyde-v2.9.0) (2026-11-01)


### Features

* **agents:** a new task in a busy worktree moves to its own ([#118](https://github.com/kyle-ssg/kyde/issues/118)) ([fb20d19](https://github.com/kyle-ssg/kyde/commit/fb20d194ea03ad136ae12135a7defcdbeacc6881))
* **agents:** Claude's prompt suggestion acts as typed text in agent tabs ([#121](https://github.com/kyle-ssg/kyde/issues/121)) ([4941f78](https://github.com/kyle-ssg/kyde/commit/4941f78a97d203a05e0d60f656f80584b059899b))
* **agents:** the Clean Up window lists finished tabs, the main checkout's too ([#126](https://github.com/kyle-ssg/kyde/issues/126)) ([11b4f48](https://github.com/kyle-ssg/kyde/commit/11b4f4873ee1dc43478ff19a872b34963d352076))
* **find:** the terminal's find bar everywhere, and text that stays inside its box ([#128](https://github.com/kyle-ssg/kyde/issues/128)) ([9b940bc](https://github.com/kyle-ssg/kyde/commit/9b940bc1902434c2b20a37caa92aa20c951bf6c4))
* **linux:** a working Linux build — AppImage releases, Ctrl shortcuts, window chrome and desktop integration ([#115](https://github.com/kyle-ssg/kyde/issues/115)) ([722dda2](https://github.com/kyle-ssg/kyde/commit/722dda208ace2bca1d71ca7257339bf56292cd21))
* **terminal:** less lag under streaming output, find in scrollback (⌘F) and a scrollbar ([#119](https://github.com/kyle-ssg/kyde/issues/119)) ([533334b](https://github.com/kyle-ssg/kyde/commit/533334bd502743fda40406ae6565a11f534688d2))
* **terminal:** your prompts to Claude stand out, ⌘↑ / ⌘↓ jump between them ([#123](https://github.com/kyle-ssg/kyde/issues/123)) ([cbf1e1b](https://github.com/kyle-ssg/kyde/commit/cbf1e1b21bd3efea0610c334e805b675b8ff7e8c))


### Bug Fixes

* **agents:** a related task in a shared worktree leaves the other agent's work alone ([#122](https://github.com/kyle-ssg/kyde/issues/122)) ([3dfa47e](https://github.com/kyle-ssg/kyde/commit/3dfa47e6ab3c794b756c9ed90f4a9c5a1f0c6282))
* **agents:** Backspace clears Claude's prompt suggestion in agent tabs ([#127](https://github.com/kyle-ssg/kyde/issues/127)) ([a2cc9b3](https://github.com/kyle-ssg/kyde/commit/a2cc9b35788eae3f8333139a0db67754d6ea0328))
* **agents:** Enter sends Claude's prompt suggestion in agent tabs ([#125](https://github.com/kyle-ssg/kyde/issues/125)) ([a7bb945](https://github.com/kyle-ssg/kyde/commit/a7bb9451605ba04c60ad0603005ea1b1cd9ac8b7))
* **onboarding:** the keymap picker fits the window ([#120](https://github.com/kyle-ssg/kyde/issues/120)) ([45ec500](https://github.com/kyle-ssg/kyde/commit/45ec500d9928405574ce1aa03c6a495eb58feec6))
* **terminal:** Claude's prompt suggestion shows fainter than your typed text ([#124](https://github.com/kyle-ssg/kyde/issues/124)) ([f5558d6](https://github.com/kyle-ssg/kyde/commit/f5558d6d4b6d647202649e192f85cbe4c6097bce))

## [2.8.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.7.0...kyde-v2.8.0) (2026-10-30)


### Features

* **agents:** an Agents view for Claude Code — projects, worktrees, GitHub, agents that outlive Kyde ([#113](https://github.com/kyle-ssg/kyde/issues/113)) ([a8accec](https://github.com/kyle-ssg/kyde/commit/a8accecc998d46fa7d00f5c4983fe58b46f15050))

## [2.7.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.6.0...kyde-v2.7.0) (2026-10-14)


### Features

* **find:** ⌘F / ⌘R in every diff view, with visible match highlights ([#97](https://github.com/kyle-ssg/kyde/issues/97)) ([7a7fac0](https://github.com/kyle-ssg/kyde/commit/7a7fac077f9e9a9fae29990f0f5f3e5d8f2c02e1))
* IntelliJ-style git log (graph + branches sidebar), Java pack, git toolbar ([#101](https://github.com/kyle-ssg/kyde/issues/101)) ([3d48016](https://github.com/kyle-ssg/kyde/commit/3d48016cc2090a9a1f9080dda39d4c44b36bcea3))
* **keyboard:** navigate menus, submenus, trees, lists and popups by keyboard ([#100](https://github.com/kyle-ssg/kyde/issues/100)) ([f37a090](https://github.com/kyle-ssg/kyde/commit/f37a090d427ad8c76cecbb0fd0dacf4c264b6bf2))
* **keymap:** Push / Pull shortcuts that follow the keymap preset ([#105](https://github.com/kyle-ssg/kyde/issues/105)) ([5d61750](https://github.com/kyle-ssg/kyde/commit/5d6175066cf0d5e5a66cf27fe284518a6b313fee))
* **keymap:** shortcut editor in Settings → Keymap ([#106](https://github.com/kyle-ssg/kyde/issues/106)) ([4e81bd1](https://github.com/kyle-ssg/kyde/commit/4e81bd1246917bc42e1593aee5d8e2afe78119e4))
* **plugins:** offer a missing language pack over diffs, not just the editor ([#104](https://github.com/kyle-ssg/kyde/issues/104)) ([94abdbd](https://github.com/kyle-ssg/kyde/commit/94abdbd8ba82c2642eb43d398a3e8221a58eb116))


### Bug Fixes

* **ci:** get main green and roll up pending dependency bumps ([#95](https://github.com/kyle-ssg/kyde/issues/95)) ([c200a20](https://github.com/kyle-ssg/kyde/commit/c200a20bd12a51881d7b833f2e3d1e4197832821))
* **commit:** don't fail a commit when an untracked file is left unticked ([#96](https://github.com/kyle-ssg/kyde/issues/96)) ([104271f](https://github.com/kyle-ssg/kyde/commit/104271f4c22e8d0314003746744267c984c36c66))

## [2.6.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.5.0...kyde-v2.6.0) (2026-08-06)


### Features

* **changelog:** add a What's New window mirroring GitHub releases ([#74](https://github.com/kyle-ssg/kyde/issues/74)) ([f39bb3d](https://github.com/kyle-ssg/kyde/commit/f39bb3d96acb544b2d3749194c768dbcdfd3fa7e))
* **instance:** restrict Kyde to one instance, opening later launches as tabs ([#75](https://github.com/kyle-ssg/kyde/issues/75)) ([8de700e](https://github.com/kyle-ssg/kyde/commit/8de700e8d75d373ef078ab10ed99e0a3388dd52d))

## [2.5.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.4.0...kyde-v2.5.0) (2026-07-27)

All shipped together in [#69](https://github.com/kyle-ssg/kyde/pull/69) ([588e364](https://github.com/kyle-ssg/kyde/commit/588e364481bb7daf730e664583d26991122382a9)).

### Features

* Cut / Copy / Paste in the file tree — context menu + ⌘X/⌘C/⌘V, paste files copied in Finder, paste clipboard image data as an image file, and drag files in from Finder (target folder highlighted); grouped context menu with icons + dividers ([#67](https://github.com/kyle-ssg/kyde/issues/67))
* Drag files/folders onto folders in the tree, with the target folder highlighted ([#65](https://github.com/kyle-ssg/kyde/issues/65))
* Rename folders, not just files — repoints open tabs, selection and expansion across the moved subtree ([#68](https://github.com/kyle-ssg/kyde/issues/68))
* Non-git projects hide git actions and explain why, with an "Initialize Git Repository" button ([#66](https://github.com/kyle-ssg/kyde/issues/66))


### Refactor

* Extract reusable modal / dialog / empty-state UI helpers, removing duplicated hand-rolled `div` chains ([#64](https://github.com/kyle-ssg/kyde/issues/64))

## [2.4.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.3.0...kyde-v2.4.0) (2026-07-25)


### Features

* ⌘⌥←/⌘⌥→ back-forward file navigation ([#54](https://github.com/kyle-ssg/kyde/issues/54)) ([2800c38](https://github.com/kyle-ssg/kyde/commit/2800c38ece6d2bf45ca81c395e55e7063a5e368e))
* Local History — per-file snapshots independent of git ([#7](https://github.com/kyle-ssg/kyde/issues/7)) ([#63](https://github.com/kyle-ssg/kyde/issues/63)) ([972842b](https://github.com/kyle-ssg/kyde/commit/972842bd72076a3b873a0951b2178084ba1d8116))


### Bug Fixes

* rollback of added files, finder git-status colors, cmd+backspace delete ([#62](https://github.com/kyle-ssg/kyde/issues/62)) ([cf44415](https://github.com/kyle-ssg/kyde/commit/cf4441542d78b8f02e279f77c7450f9d04717d9f))

## [2.3.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.2.0...kyde-v2.3.0) (2026-07-17)


### Features

* ⌘-click imports to open the referenced file ([#52](https://github.com/kyle-ssg/kyde/issues/52)) ([9f818fa](https://github.com/kyle-ssg/kyde/commit/9f818fa8309dd5655332e20bbab31c82d1386649))
* compare two files with a bidirectional apply gutter ([#42](https://github.com/kyle-ssg/kyde/issues/42)) ([#51](https://github.com/kyle-ssg/kyde/issues/51)) ([3d4c867](https://github.com/kyle-ssg/kyde/commit/3d4c86768ed4f9b9dc460fe58be77b1c71067dfc))
* error highlighting — parse-error squiggles, on by default per pack ([#48](https://github.com/kyle-ssg/kyde/issues/48)) ([444dafd](https://github.com/kyle-ssg/kyde/commit/444dafdb1893d86034d75e517f905b49167da733))
* Sort Lines + Sort Object Keys ([#50](https://github.com/kyle-ssg/kyde/issues/50)) ([3605506](https://github.com/kyle-ssg/kyde/commit/36055069824be62535dfd9f12a7a0d853e2e5c84))

## [2.2.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.1.0...kyde-v2.2.0) (2026-07-17)


### Features

* merge view — branch merging with IntelliJ-style conflict resolution ([#46](https://github.com/kyle-ssg/kyde/issues/46)) ([f3ff30b](https://github.com/kyle-ssg/kyde/commit/f3ff30b7df1c010b5f2ecad8e632152262778334))


### Bug Fixes

* keep history/push diff panes open across window refocus ([#40](https://github.com/kyle-ssg/kyde/issues/40)) ([4d43bd6](https://github.com/kyle-ssg/kyde/commit/4d43bd62bca358c2ad92f308ce1ed756406bd3ae))

## [2.1.0](https://github.com/kyle-ssg/kyde/compare/kyde-v2.0.1...kyde-v2.1.0) (2026-07-14)


### Features

* partial commits — stage selected hunks from the diff gutter ([#33](https://github.com/kyle-ssg/kyde/issues/33)) ([ed00c1a](https://github.com/kyle-ssg/kyde/commit/ed00c1a27d886772875b335b53e45255599e644e))
* show +/− line stats — change-set total on the tree root, per-file in the diff pill ([#36](https://github.com/kyle-ssg/kyde/issues/36)) ([9a2d84b](https://github.com/kyle-ssg/kyde/commit/9a2d84bef075722c380d2d50cdc56bdb123a367e))
* worktree switcher — jump between worktrees without leaving the app ([#37](https://github.com/kyle-ssg/kyde/issues/37)) ([bcd3222](https://github.com/kyle-ssg/kyde/commit/bcd3222aaea425d36ce4efa117f0936f2dd111cf))

## [2.0.1](https://github.com/kyle-ssg/kyde/compare/kyde-v2.0.0...kyde-v2.0.1) (2026-07-13)


### Bug Fixes

* reliability, async git IO, god-struct decomposition, and CI/supply-chain fixes ([#31](https://github.com/kyle-ssg/kyde/issues/31)) ([060dcf9](https://github.com/kyle-ssg/kyde/commit/060dcf96dbb51b5ccfa14c8817676394f4e3c5ea))

## [2.0.0](https://github.com/kyle-ssg/kyde/compare/kyde-v1.3.0...kyde-v2.0.0) (2026-06-27)


### ⚠ BREAKING CHANGES

* cargo workspace and UX improvements ([#23](https://github.com/kyle-ssg/kyde/issues/23))

### Features

* cargo workspace and UX improvements ([#23](https://github.com/kyle-ssg/kyde/issues/23)) ([dafd38b](https://github.com/kyle-ssg/kyde/commit/dafd38b18b5894a3c1a2dd5e85e0b94f82a4253a))


### Bug Fixes

* unblock release-please on the Cargo workspace refactor ([416eb0f](https://github.com/kyle-ssg/kyde/commit/416eb0fe8af48b424accc4431a9e61c7cc05d4fe))

## [1.3.0](https://github.com/kyle-ssg/kyde/compare/kyde-v1.2.0...kyde-v1.3.0) (2026-06-24)


### Features

* jump between changes ([c7c8f48](https://github.com/kyle-ssg/kyde/commit/c7c8f482fc07908f3875088c02446470c66bf22e))
* terminal full screen ([1fc849a](https://github.com/kyle-ssg/kyde/commit/1fc849adf008b0493198cea3323208328b86d2a9))

## [1.2.0](https://github.com/kyle-ssg/kyde/compare/kyde-v1.1.0...kyde-v1.2.0) (2026-06-23)


### Features

* Intel Mac Support ([f5d895d](https://github.com/kyle-ssg/kyde/commit/f5d895d7ae769d1afa4903657b9d5acd56866fc4))
* Intel Mac Support ([4973472](https://github.com/kyle-ssg/kyde/commit/4973472a8e118ac749e43813942c566391ec2e5a))

## [1.1.0](https://github.com/kyle-ssg/kyde/compare/kyde-v1.0.0...kyde-v1.1.0) (2026-06-23)


### Features

* Add collapse feature to Git history ([1ecb421](https://github.com/kyle-ssg/kyde/commit/1ecb421fe6f8c54943915675564e5ebdd8cd2471))
* add commit and push tabs ([01202c4](https://github.com/kyle-ssg/kyde/commit/01202c4aff68ed1230984cc5880b3cbbd1e924e7))
* git history ([0b8d7b1](https://github.com/kyle-ssg/kyde/commit/0b8d7b1ab5326a4c2ab35eb4596d44d82ffd4e8e))
* Git History ([f691824](https://github.com/kyle-ssg/kyde/commit/f691824db4d326ca992f6d54952a0938ffbf8de3))
* self-update ([f394b5a](https://github.com/kyle-ssg/kyde/commit/f394b5ade94cb23829a47bbc7de0bc4aa7b3f078))
* self-update ([35d84e3](https://github.com/kyle-ssg/kyde/commit/35d84e30f738020dba436e104e117ad27370b553))


### Bug Fixes

* new branch upstrea ([c38f729](https://github.com/kyle-ssg/kyde/commit/c38f7294e7609207550c0e165d1d0282bc39aa9c))
* new branch upstrea ([53b84d6](https://github.com/kyle-ssg/kyde/commit/53b84d653b6c77e2158ccace532e4d31a6303c14))

## [1.0.0](https://github.com/kyle-ssg/kyde/compare/kyde-v0.3.0...kyde-v1.0.0) (2026-06-22)


### ⚠ BREAKING CHANGES

* terminal

### Features

* terminal ([ddffbf5](https://github.com/kyle-ssg/kyde/commit/ddffbf5b61d2857ce4c20cf69bf22f723e9c3de1))

## [0.3.0](https://github.com/kyle-ssg/kyde/compare/kyde-v0.2.0...kyde-v0.3.0) (2026-06-22)


### Features

* pull and fetch ([5f91eab](https://github.com/kyle-ssg/kyde/commit/5f91eabb22675386e5d35102600a86c34c89a1dd))


### Bug Fixes

* auto recover git pushes ([945d3eb](https://github.com/kyle-ssg/kyde/commit/945d3eb85200f4a7f7dd20f6552b400bde67356d))
* fmt ([47b61c7](https://github.com/kyle-ssg/kyde/commit/47b61c7e46b51924be83f04a48b11dc97a3afc37))
* prevent UI freeze on Find in Files in large repos ([07d1528](https://github.com/kyle-ssg/kyde/commit/07d1528d38f7691962439af81821cc7ce917beef))

## [0.2.0](https://github.com/kyle-ssg/kyde/compare/kyde-v0.1.1...kyde-v0.2.0) (2026-06-22)


### Features

* Kyde - A fast native commit and diff code editor ([28038bc](https://github.com/kyle-ssg/kyde/commit/28038bccef15f3d81da4b5e18e26d5c8f5fa2e89))
* release signing secret names and notarize via Apple ID ([9b402ee](https://github.com/kyle-ssg/kyde/commit/9b402eee75c4e782637a8ee49cbc4dd0028628c7))

## [0.1.1](https://github.com/kyle-ssg/kyde/compare/kyde-v0.1.0...kyde-v0.1.1) (2026-06-21)


### Bug Fixes

* **macos:** ad-hoc codesign the .app bundle so downloads aren't flagged damaged ([530dd4a](https://github.com/kyle-ssg/kyde/commit/530dd4acb0b548fceff6178bb27b392b468041c4))

## 0.1.0 (2026-06-21)


### Features

* Kyde A fast native commit and diff code editor ([786e740](https://github.com/kyle-ssg/kyde/commit/786e740eec57949476a511d8e52aae7ec8854665))


### Bug Fixes

* cargo lock ([e1fb959](https://github.com/kyle-ssg/kyde/commit/e1fb95903cd36de597ebe3080984694ed3314097))
* clippy ([6125697](https://github.com/kyle-ssg/kyde/commit/6125697f2d93182e76a102675c589dbbc6d834d2))

## [0.1.0] - 2026-06-20

Initial release.

[0.1.0]: https://github.com/kyle-ssg/Kyde/releases/tag/v0.1.0
