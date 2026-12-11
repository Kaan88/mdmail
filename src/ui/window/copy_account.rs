//! Copy a frozen menu selection to a folder of its own account or of another connected one
//! (Bulwark 1.22.2 "Copy to": the messages' own login first, then the others).
use super::*;
use super::status::StatusKind;
use super::winmenu::WinMenu;
use super::mail_transfer::{progress_for, JobKind};
use super::reading::Cmd;
use mdshared_ui::submenu::{ChildrenWanted, FolderRow, MarkedNode};
use crate::{copymsg, unified};
use std::sync::atomic::Ordering;

type Clients = std::collections::HashMap<String, Arc<jmap::Client>>;

impl Shell {
    fn copy_selection(&self, ids: &[String]) -> (Vec<(String, copymsg::Place)>, Clients) {
        let active = unified::active_user();
        let clients: Clients = unified::connected().into_iter().collect();
        let items = ids.iter().filter_map(|id| {
            let login = mail::owner(id).unwrap_or_else(|| active.clone());
            let account = mail::shared_account(id).or_else(|| clients.get(&login).map(|c| c.account.clone()))?;
            Some((unified::real_id(id).into(), copymsg::Place { login, account }))
        }).collect();
        (items, clients)
    }

    fn copy_targets(&self, ids: &[String]) -> Vec<(copymsg::Place, String)> {
        if self.demo {
            let mut v: Vec<_> = demo::accounts().into_iter().enumerate().map(|(i, account)|
                (copymsg::Place { login: self.demo_login(i), account: account.id }, account.name)).collect();
            v.sort_by_key(|(place, _)| place.login != mail::view_login());
            return v;
        }
        let (items, clients) = self.copy_selection(ids);
        let mut targets = Vec::new();
        for (login, c) in &clients {
            let place = copymsg::Place { login: login.clone(), account: c.account.clone() };
            if c.session["accounts"][&place.account]["isReadOnly"] == true { continue; }
            let sidebar = self.accounts.iter().find(|a| a.login.key == *login).map(|a| a.name.as_str());
            let named = c.session["accounts"][&place.account]["name"].as_str().unwrap_or("");
            targets.push((place, copy_label(login, [sidebar.unwrap_or(""), &c.username, named]), crate::identities::url_hostname(&c.base)));
        }
        let labels: Vec<String> = targets.iter().map(|t| t.1.clone()).collect();
        // the same name on two servers: say which server
        for t in &mut targets {
            if labels.iter().filter(|l| **l == t.1).count() > 1 && !t.2.is_empty() { t.1 = format!("{} ({})", t.1, t.2); }
        }
        let mut targets: Vec<_> = targets.into_iter().map(|(place, label, _)| (place, label)).collect();
        // the messages' own account first (its folders take a copy as a second folder)
        let own = |place: &copymsg::Place| items.iter().any(|(_, source)| source.login == place.login && source.account == place.account);
        targets.sort_by(|a, b| own(&b.0).cmp(&own(&a.0)).then_with(|| a.1.cmp(&b.1)).then_with(|| a.0.login.cmp(&b.0.login)).then_with(|| a.0.account.cmp(&b.0.account)));
        targets
    }

    /// Each writable account opens a folder level whose load belongs to this cascade.
    pub(super) fn copy_rows(&self, ids: &[String]) -> Vec<MarkedNode<Pick>> {
        self.copy_targets(ids).into_iter().map(|(place, name)| {
            let row = Item::new(Pick::Do(Cmd::CopyFolders(place)), menu::escape_access(&name)).icon(icons::FOLDER);
            MarkedNode::lazy(row, "Loading…").when_empty("No writable folders")
        }).collect()
    }

    pub(super) fn load_copy_children(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some((generation, wanted)) = self.menu.as_mut().and_then(WinMenu::take_wanted) else {
            return self.install_copy_picker(cx);
        };
        for request in wanted {
            // a folder's Rules submenu (`window/folder_menu.rs`)
            if let Pick::Folder(login, super::folder_menu::FCmd::Rules(folder)) = &request.id {
                let (login, folder) = (login.clone(), folder.clone());
                self.load_folder_rules(request, generation.clone(), login, folder);
                continue;
            }
            let Pick::Do(Cmd::CopyFolders(place)) = &request.id else { continue };
            let place = place.clone();
            let Some(WinMenu::Tree(_, state)) = self.menu.as_mut() else { return };
            if state.copy_loads.contains_key(&place) { continue; }
            state.copy_loads.insert(place.clone(), None);
            if self.demo {
                let result = demo::accounts().iter().position(|a| a.id == place.account)
                    .map(|i| copymsg::folder_choices(&demo::mailboxes(i))).ok_or("Account unavailable".into());
                self.copy_folder_choices(cx, &generation, &request, place, result);
            } else if let Some(client) = unified::cached(&place.login) {
                let generation = generation.clone();
                std::thread::spawn(move || {
                    let result = unified::mailboxes_of(&client, &place.account).map(|boxes| copymsg::folder_choices(&boxes));
                    post::hop(move |sh, cx| sh.copy_folder_choices(cx, &generation, &request, place, result));
                });
            } else {
                self.copy_folder_choices(cx, &generation, &request, place, Err("Account unavailable".into()));
            }
        }
        self.install_copy_picker(cx);
    }

    fn copy_folder_choices(&mut self, cx: &mut Cx<'_, Msg>, generation: &Arc<()>, request: &ChildrenWanted<Pick>, place: copymsg::Place, result: Result<copymsg::Choices, String>) {
        let Some(WinMenu::Tree(cascade, current)) = self.menu.as_mut() else { return };
        if !Arc::ptr_eq(&current.generation, generation) { return; }
        match result {
            Ok(choices) => { current.copy_loads.insert(place, Some(choices)); }
            Err(_) => {
                current.copy_loads.remove(&place);
                if cascade.set_failed_for(&request.path, &request.id, "Could not load folders") {
                    cx.request_redraw_all();
                }
            }
        }
        self.install_copy_picker(cx);
    }

    /// Lazy rows accept ordinary children only. Replace the account rows once the open
    /// account's folders arrive, then reopen that account as a picker at the same level.
    fn install_copy_picker(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(WinMenu::Tree(cascade, state)) = self.menu.as_mut() else { return };
        let &[copy_index, account_index] = cascade.path() else { return };
        if cascade.folder_picker_level().is_some() { return; }
        let Some(accounts) = cascade.menu(1) else { return };
        let Some(Item { id: Pick::Do(Cmd::CopyFolders(place)), .. }) = accounts.items.get(account_index) else { return };
        if !state.copy_loads.get(place).is_some_and(Option::is_some) { return; }
        let children: Vec<_> = accounts.items.iter().cloned().map(|item| {
            let Pick::Do(Cmd::CopyFolders(place)) = &item.id else { return MarkedNode::new(item) };
            let Some(Some(choices)) = state.copy_loads.get(place) else {
                return MarkedNode::lazy(item, "Loading…").when_empty("No writable folders");
            };
            let rows = choices.iter().map(|(mailbox, name, depth)| {
                let dest = copymsg::Dest { place: place.clone(), mailbox: mailbox.clone() };
                FolderRow::new(Pick::Do(Cmd::CopyTo(dest)), name.clone(), *depth).with_icon(icons::FOLDER)
            });
            MarkedNode::folder_picker(item.clone(), super::reading::folder_picker(rows, None).when_empty("No writable folders"))
        }).collect();
        if cascade.set_children_for(&[copy_index], &Pick::Do(Cmd::CopyAccount), children) {
            cascade.highlight(1, account_index);
            cascade.key(&KeyName::Right);
            cx.request_redraw_all();
        }
    }

    pub(super) fn ask_copy_messages(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, dest: copymsg::Dest, expand: bool) {
        if expand {
            let (again, target) = (ids.clone(), dest.clone());
            if self.with_complete_rows(cx, &ids, move |sh, cx| sh.ask_copy_messages(cx, again, target, true)) { return; }
        }
        let conversations = (expand && mail::all_conversation_rows(&ids)).then_some(ids.len());
        let ids = if expand { mail::action_ids(&ids) } else { ids };
        if let Some(conversations) = conversations.filter(|n| ids.len() > 1 || *n > 1) {
            self.ask_open(super::folder_menu::Ask::CopyConversation { ids, dest, generation: mail::list_generation(), conversations });
            cx.request_redraw_all();
        } else {
            self.copy_messages(cx, ids, dest);
        }
    }

    pub(super) fn copy_messages(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, dest: copymsg::Dest) {
        let Some(ids) = super::reading::still_here(&ids, |id| mail::has_email(id) || self.card_is_here(id)
            || self.rx.msg.as_ref().is_some_and(|m| m["id"] == id)) else { return };
        if self.demo {
            self.status = "Demo: the selected messages would be copied; the originals stay here.".into();
            return cx.request_redraw_all();
        }
        let Session::Live { client: active, .. } = &self.session else { return };
        let active = active.clone();
        if !self.copy_targets(&ids).iter().any(|(place, _)| *place == dest.place) {
            self.status = "That destination is no longer available.".as_warning();
            return;
        }
        let (mut items, clients) = self.copy_selection(&ids);
        let Some(dst) = clients.get(&dest.place.login).cloned() else { return };
        let missing = ids.len() - items.len();
        // Some servers share the same account with multiple logins. Do not copy into itself.
        for (_, place) in &mut items {
            if place.account == dest.place.account && clients.get(&place.login).is_some_and(|src| src.base == dst.base) {
                place.login.clone_from(&dest.place.login);
            }
        }
        let plan = copymsg::plan(&items, &dest.place);
        let login = dest.place.login.clone();
        let Some(cancel) = self.start_transfer(JobKind::Copy) else { return cx.request_redraw_all() };
        let observe = self.ai_copy_observer();
        cx.request_redraw_all();
        std::thread::spawn(move || {
            let res = (|| {
                let connected = |login: &str, candidate: &Arc<jmap::Client>| {
                    unified::cached(login).is_some_and(|current| Arc::ptr_eq(&current, candidate) && !current.is_rejected())
                };
                if !connected(&dest.place.login, &dst) { return Err("The destination account is no longer connected."); }
                let sides: std::collections::HashMap<_, _> = clients.iter()
                    .filter(|(login, client)| connected(login, client))
                    .map(|(login, client)| (login.as_str(), copymsg::ObservedSide { client, observe: &observe }))
                    .collect();
                let side = |login: &str| sides.get(login).map(|side| side as &dyn copymsg::Side);
                let mut progress = progress_for(&cancel);
                let mut cancelled = false;
                let mut report = copymsg::run_with_progress(&plan, &dest, dst.as_ref(), &side, true, |done, total| {
                    progress(done + missing, total + missing);
                    cancelled = done < total && cancel.load(Ordering::Relaxed);
                    !cancelled
                });
                report.failed.extend((0..missing).map(|_| (String::new(), "The source account is not connected.".into())));
                let summary = copymsg::summary(&report, true);
                // none copied: an error; some left out or stopped: a warning
                let kind = if report.failed.is_empty() && !cancelled { StatusKind::Success }
                    else if report.copied.is_empty() && !report.failed.is_empty() { StatusKind::Error } else { StatusKind::Warning };
                Ok((if cancelled { format!("Copy cancelled. {summary}") } else { summary }, kind))
            })();
            post::hop(move |sh, cx| {
                crate::ctxmenu::folders_changed(&login);
                if !sh.finish_transfer(&cancel) { return; }
                cx.request_redraw_all();
                if !sh.is_live(&active) { return; }
                sh.status = match res { Ok((said, kind)) => Status::new(kind, said), Err(e) => Status::error(format!("Could not copy: {e}")) };
                sh.reload_folders_from(true);
                sh.sync_list();
            });
        });
    }
}

/// The Copy to submenu names an account as the sidebar does: its sidebar name, else the client's
/// own user name, else the session's account name, else the login id. In memory only, so the menu
/// never waits on the login store or the keychain.
fn copy_label(login: &str, candidates: [&str; 3]) -> String {
    candidates.into_iter().map(str::trim).find(|c| !c.is_empty()).unwrap_or(login).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guid_login_is_named_by_the_sidebar_then_the_fallbacks() {
        let guid = "3f2b8c1e-0000-4000-8000-123456789abc";
        assert_eq!(copy_label(guid, ["me@example.com", "other", "Session"]), "me@example.com");
        assert_eq!(copy_label(guid, ["", "user@host", "Session"]), "user@host");
        assert_eq!(copy_label(guid, [" ", "", "Session name"]), "Session name");
        assert_eq!(copy_label(guid, ["", " ", ""]), guid);
    }
}
