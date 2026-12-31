#!/usr/bin/env python3
"""Embed the native "My devices" page (`cosmic-settings minos`) into upstream `cosmic-settings`,
and the user's fingerprints into its Users page."""

import pathlib
import shutil
import sys


def patch_once(path: pathlib.Path, old: str, new: str, marker: str) -> None:
    text = path.read_text()
    if marker in text:
        return
    if old not in text:
        raise RuntimeError(f"anchor not found in {path}:\n{old}")
    path.write_text(text.replace(old, new, 1))


def embed_fingerprints(root: pathlib.Path, module_rs: pathlib.Path, i18n: pathlib.Path) -> None:
    users = root / "cosmic-settings/src/pages/system/users"
    shutil.copyfile(module_rs, users / "fingerprints.rs")

    for texts in sorted(i18n.glob("*.ftl")):
        target = root / "i18n" / texts.stem / "cosmic_settings.ftl"
        if "\nfingerprints = " not in target.read_text():
            with target.open("a") as f:
                f.write(texts.read_text())

    users_mod = users / "mod.rs"
    for old, new in [
        ("mod getent;", "mod fingerprints;\nmod getent;"),
        (
            "    password_confirm_hidden: bool,\n}",
            "    password_confirm_hidden: bool,\n    fingerprints: fingerprints::State,\n}",
        ),
        (
            "            password_confirm_hidden: true,\n        }",
            "            password_confirm_hidden: true,\n"
            "            fingerprints: fingerprints::State::default(),\n        }",
        ),
        (
            "    Edit(usize, EditorField, String),",
            "    Edit(usize, EditorField, String),\n    Fingerprints(fingerprints::Message),",
        ),
        (
            "        let dialog = self.dialog.as_ref()?;",
            "        if let Some(dialog) = self.fingerprints.dialog() {\n"
            "            return Some(dialog.map(|m| pages::Message::User(Message::Fingerprints(m))));\n"
            "        }\n\n"
            "        let dialog = self.dialog.as_ref()?;",
        ),
        (
            "        self.on_enter_handle = Some(handle);\n        task\n",
            "        self.on_enter_handle = Some(handle);\n"
            "        cosmic::Task::batch([\n"
            "            task,\n"
            "            fingerprints::State::load()\n"
            "                .map(|m| pages::Message::User(Message::Fingerprints(m))),\n"
            "        ])\n",
        ),
        (
            "    fn on_leave(&mut self) -> cosmic::Task<crate::pages::Message> {",
            "    fn on_leave(&mut self) -> cosmic::Task<crate::pages::Message> {\n"
            "        self.fingerprints.leave();",
        ),
        (
            "            Message::None => (),",
            "            Message::None => (),\n\n"
            "            Message::Fingerprints(message) => {\n"
            "                return self\n"
            "                    .fingerprints\n"
            "                    .update(message)\n"
            "                    .map(|m| Message::Fingerprints(m).into());\n"
            "            }",
        ),
        (
            "                            .add(settings::item(&page.password_label, password))\n",
            "                            .add(settings::item(&page.password_label, password));\n"
            "                        // fprintd lets users manage only their own fingers.\n"
            "                        if user.id == page.current_user_id {\n"
            "                            user_list =\n"
            "                                page.fingerprints.rows(user_list, Message::Fingerprints);\n"
            "                        }\n"
            "                        user_list = user_list\n",
        ),
    ]:
        patch_once(users_mod, old, new, new)


def list_homed_accounts(root: pathlib.Path) -> None:
    """Puts systemd-homed accounts on the Users page: `getent passwd` finds them only by UID."""
    users = root / "cosmic-settings/src/pages/system/users"
    patch_once(
        users / "getent.rs",
        "pub fn group() -> Vec<Group> {",
        """/// One user by UID, also one that is left out of the full list.
pub fn passwd_by_uid(uid: u64) -> Option<PasswdUser> {
    let output = std::process::Command::new("getent")
        .args(["passwd", &uid.to_string()])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    std::str::from_utf8(&output.stdout).ok()?.trim().parse().ok()
}

pub fn group() -> Vec<Group> {""",
        "pub fn passwd_by_uid(",
    )
    users_mod = users / "mod.rs"
    patch_once(
        users_mod,
        "        let passwd_users = getent::passwd(uid_range());",
        """        let range = uid_range();
        let mut passwd_users = getent::passwd(range);""",
        "let mut passwd_users = getent::passwd(range);",
    )
    patch_once(
        users_mod,
        "        for user in passwd_users {",
        """        let mut known = vec![uid];
        if let Ok(accounts) = accounts_zbus::AccountsProxy::new(&conn).await
            && let Ok(cached) = accounts.list_cached_users().await
        {
            known.extend(cached.iter().filter_map(|path| {
                path.as_str().rsplit_once("/User")?.1.parse::<u64>().ok()
            }));
        }
        for id in known {
            if (range.0..=range.1).contains(&id)
                && !passwd_users.iter().any(|user| user.uid == id)
                && let Some(user) = getent::passwd_by_uid(id)
            {
                passwd_users.push(user);
            }
        }

        for user in passwd_users {""",
        "let mut known = vec![uid];",
    )


def change_homed_password(root: pathlib.Path, module_rs: pathlib.Path) -> None:
    """Changes the password of systemd-homed accounts, and shows when a change fails."""
    users = root / "cosmic-settings/src/pages/system/users"
    shutil.copyfile(module_rs, users / "homed.rs")

    users_mod = users / "mod.rs"
    text = users_mod.read_text()
    if "mod homed;" in text:
        return

    # The whole handler: it closed the dialog first and dropped the result.
    start = text.index("            Message::SaveNewPassword(user) => {")
    end = text.index("            Message::LoadPage(uid, users) => {")
    text = (
        text[:start]
        + """            Message::SaveNewPassword(user) => {
                self.password_saving = true;
                self.password_error = None;

                return cosmic::task::future(async move {
                    let result = save_password(&user).await;
                    if let Err(why) = &result {
                        tracing::error!(?why, "failed to set password");
                    }
                    Message::SavedPassword(result.map_err(|why| homed::error_text(&why)))
                });
            }

            Message::SavedPassword(result) => {
                self.password_saving = false;
                match result {
                    Ok(()) => self.dialog = None,
                    Err(why) => self.password_error = Some(why),
                }
            }

"""
        + text[end:]
    )
    users_mod.write_text(text)

    for old, new in [
        ("mod getent;", "mod getent;\nmod homed;"),
        (
            "    password_confirm: String,\n    full_name_edit: bool,",
            "    password_confirm: String,\n"
            "    password_current: String,\n"
            "    homed: bool,\n"
            "    full_name_edit: bool,",
        ),
        (
            "    password_confirm_hidden: bool,\n",
            "    password_error: Option<String>,\n"
            "    password_saving: bool,\n"
            "    password_confirm_hidden: bool,\n",
        ),
        (
            "            password_confirm_hidden: true,\n",
            "            password_error: None,\n"
            "            password_saving: false,\n"
            "            password_confirm_hidden: true,\n",
        ),
        (
            "    SaveNewPassword(User),\n",
            "    SaveNewPassword(User),\n    SavedPassword(Result<(), String>),\n",
        ),
        (
            "                full_name_edit: false,\n",
            "                password_current: String::new(),\n"
            "                homed: homed::is_homed(&conn, user.uid).await,\n"
            "                full_name_edit: false,\n",
        ),
        (
            "            Message::Dialog(dialog) => {\n",
            "            Message::Dialog(dialog) => {\n                self.password_error = None;\n",
        ),
        (
            "                } else if user.password.is_empty() || user.password_confirm.is_empty() {\n",
            "                } else if user.password.is_empty()\n"
            "                    || user.password_confirm.is_empty()\n"
            "                    || (user.homed && user.password_current.is_empty())\n"
            "                    || self.password_saving\n"
            "                {\n",
        ),
        (
            """                let cancel_button =
                    widget::button::standard(fl!("cancel")).on_press(Message::Dialog(None));

                widget::dialog()
                    .title(fl!("change-password"))
                    .control(
                        widget::ListColumn::default()
                            .add(password_input)
                            .add(password_confirm_input),
                    )
""",
            """                let cancel_button = widget::button::standard(fl!("cancel"))
                    .on_press_maybe((!self.password_saving).then_some(Message::Dialog(None)));

                let mut inputs = widget::ListColumn::default();
                if user.homed {
                    inputs = inputs.add(widget::container(
                        widget::secure_input("", &user.password_current, None, true)
                            .label(fl!("password-current"))
                            .on_input(|value| {
                                Message::Dialog(Some(Dialog::UpdatePassword(User {
                                    password_current: value,
                                    ..user.clone()
                                })))
                            }),
                    ));
                }

                // Never without a body: a field loses the keyboard when one appears or goes away.
                let body = match &self.password_error {
                    Some(why) => why.clone(),
                    None if user.homed => fl!("password-desc", "current"),
                    None => fl!("password-desc"),
                };

                widget::dialog()
                    .title(fl!("change-password"))
                    .body(body)
                    .control(inputs.add(password_input).add(password_confirm_input))
""",
        ),
        (
            "fn permission_was_denied(",
            """async fn save_password(user: &User) -> zbus::Result<()> {
    let conn = zbus::Connection::system().await?;
    if user.homed {
        return homed::change_password(&conn, user.id, &user.password_current, &user.password)
            .await;
    }

    let account = accounts_zbus::UserProxy::from_uid(&conn, user.id).await?;
    let password_hashed = hash_password(&user.password);
    request_permission_on_denial(&conn, || account.set_password(&password_hashed, "")).await
}

fn permission_was_denied(""",
        ),
    ]:
        patch_once(users_mod, old, new, new)

    # The label of the new password, in this dialog only: the other one creates an account.
    text = users_mod.read_text()
    head, dialog = text.split("            Dialog::UpdatePassword(user) => {\n", 1)
    dialog = dialog.replace(".label(&self.password_label)", '.label(fl!("password-new"))', 1)
    users_mod.write_text(head + "            Dialog::UpdatePassword(user) => {\n" + dialog)


def add_updates_page(root: pathlib.Path, page_rs: pathlib.Path) -> None:
    """System > Updates (`cosmic-settings updates`)."""
    src = root / "cosmic-settings/src"
    shutil.copyfile(page_rs, src / "pages/system/updates.rs")
    for path, old, new in [
        ("pages/system/mod.rs", "pub mod info;\n", "pub mod info;\npub mod updates;\n"),
        (
            "pages/system/mod.rs",
            '        #[cfg(feature = "page-about")]\n        {',
            "        page = page.sub_page::<updates::Page>();\n\n"
            '        #[cfg(feature = "page-about")]\n        {',
        ),
        (
            "pages/mod.rs",
            "    Minos(minos::Message),\n",
            "    Minos(minos::Message),\n    Updates(system::updates::Message),\n",
        ),
        ("main.rs", "    Minos,\n", "    Minos,\n    /// Updates of MinOS\n    Updates,\n"),
        (
            "app.rs",
            "            PageCommands::System => ",
            "            PageCommands::Updates => self.pages.page_id::<system::updates::Page>(),\n"
            "            PageCommands::System => ",
        ),
        (
            "app.rs",
            "                crate::pages::Message::Minos(message) => {",
            "                crate::pages::Message::Updates(message) => {\n"
            "                    if let Some(page) = self.pages.page_mut::<system::updates::Page>() {\n"
            "                        return page.update(message).map(Into::into);\n"
            "                    }\n"
            "                }\n"
            "                crate::pages::Message::Minos(message) => {",
        ),
    ]:
        patch_once(src / path, old, new, new)


def main() -> int:
    if len(sys.argv) != 7:
        print(
            "usage: apply-cosmic-settings-minos.py <cosmic_settings_app_dir> <cosmic_settings_minos_page.rs>"
            " <cosmic_settings_fingerprints.rs> <i18n_dir> <cosmic_settings_homed.rs> <cosmic_settings_updates_page.rs>",
            file=sys.stderr,
        )
        return 2

    root = pathlib.Path(sys.argv[1])
    page_rs = pathlib.Path(sys.argv[2])

    # 1. Copy `minos.rs` into `cosmic-settings/src/pages/minos.rs`
    cs_dir = root / "cosmic-settings"
    shutil.copyfile(page_rs, cs_dir / "src/pages/minos.rs")

    # 2. Expose `serde_json` (already in workspace Cargo.lock & cargoDeps) to `cosmic-settings`
    cargo_toml = cs_dir / "Cargo.toml"
    patch_once(
        cargo_toml,
        'serde = { version = "1.0.229", features = ["derive"] }',
        'serde = { version = "1.0.229", features = ["derive"] }\nserde_json = "1"',
        'serde_json = "1"',
    )

    # 3. `cosmic-settings/src/pages/mod.rs`: declare `pub mod minos;` and `Message::Minos`
    pages_mod = cs_dir / "src/pages/mod.rs"
    patch_once(
        pages_mod,
        "pub mod system;",
        "pub mod minos;\npub mod system;",
        "pub mod minos;",
    )
    patch_once(
        pages_mod,
        "    CloseContextDrawer,\n}",
        "    Minos(minos::Message),\n\n    CloseContextDrawer,\n}",
        "Minos(minos::Message)",
    )

    # 4. `cosmic-settings/src/main.rs`: add `PageCommands::Minos` (`cosmic-settings minos`)
    main_rs = cs_dir / "src/main.rs"
    patch_once(
        main_rs,
        "    /// System & Accounts settings page\n    System,",
        "    /// MinOS AI & UXP Devices settings page\n    Minos,\n    /// System & Accounts settings page\n    System,",
        "    Minos,",
    )

    # 5. `cosmic-settings/src/app.rs`: map `PageCommands::Minos`, insert sidebar page, dispatch `Message::Minos`
    app_rs = cs_dir / "src/app.rs"
    patch_once(
        app_rs,
        "use crate::pages::{self, applications, system, time};",
        "use crate::pages::{self, applications, minos, system, time};",
        "minos, system",
    )
    patch_once(
        app_rs,
        "            PageCommands::System => self.pages.page_id::<system::Page>(),",
        "            PageCommands::Minos => self.pages.page_id::<minos::Page>(),\n            PageCommands::System => self.pages.page_id::<system::Page>(),",
        "PageCommands::Minos =>",
    )
    patch_once(
        app_rs,
        "        let desktop_id = app.insert_page::<desktop::Page>().id();",
        "        app.insert_page::<minos::Page>();\n        let desktop_id = app.insert_page::<desktop::Page>().id();",
        "app.insert_page::<minos::Page>();",
    )
    patch_once(
        app_rs,
        "                crate::pages::Message::Page(page) => {",
        "                crate::pages::Message::Minos(message) => {\n                    if let Some(page) = self.pages.page_mut::<minos::Page>() {\n                        return page.update(message).map(Into::into);\n                    }\n                }\n\n                crate::pages::Message::Page(page) => {",
        "crate::pages::Message::Minos(message)",
    )

    # 6. Users page: fingerprints under the password, and systemd-homed accounts
    embed_fingerprints(
        root,
        pathlib.Path(sys.argv[3]),
        pathlib.Path(sys.argv[4]),
    )
    list_homed_accounts(root)
    change_homed_password(root, pathlib.Path(sys.argv[5]))

    # 7. System > Updates
    add_updates_page(root, pathlib.Path(sys.argv[6]))

    print(f"cosmic-settings-minos: embedded the My devices page in {root}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
