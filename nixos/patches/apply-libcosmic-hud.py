#!/usr/bin/env python3
"""Inject the MinOS Tier B HUD menu bridge into a vendored libcosmic crate."""

import pathlib
import shutil
import sys


def find_libcosmic_dirs(root: pathlib.Path) -> list[pathlib.Path]:
    found = []
    for p in root.rglob("Cargo.toml"):
        if "libcosmic" not in p.parent.name:
            continue
        src = p.parent / "src"
        if (src / "lib.rs").is_file() and (src / "widget/menu/menu_tree.rs").is_file():
            found.append(p.parent)
    return found


def patch_once(path: pathlib.Path, old: str, new: str, marker: str) -> None:
    text = path.read_text()
    if marker in text:
        return
    if old not in text:
        raise RuntimeError(f"anchor not found in {path}:\n{old}")
    path.write_text(text.replace(old, new, 1))


def patch_libcosmic(libcosmic_dir: pathlib.Path, bridge_rs: pathlib.Path) -> None:
    # 0. Cargo.toml: strip X11 from default features (MinOS is Wayland-only)
    cargo_toml = libcosmic_dir / "Cargo.toml"
    ct_text = cargo_toml.read_text()
    if '\n    "x11",\n' in ct_text:
        cargo_toml.write_text(ct_text.replace('\n    "x11",\n', "\n", 1))
        print(f"libcosmic-hud: stripped default x11 feature in {cargo_toml}")

    src = libcosmic_dir / "src"
    shutil.copyfile(bridge_rs, src / "hud_bridge.rs")

    # 1. src/lib.rs: append pub(crate) mod hud_bridge; after inner attributes/docs
    lib_rs = src / "lib.rs"
    lib_text = lib_rs.read_text()
    if "mod hud_bridge;" not in lib_text:
        lib_rs.write_text(lib_text.rstrip() + "\n\npub(crate) mod hud_bridge;\n")

    # 2. src/widget/menu/menu_tree.rs: add hud_meta field + record labels/actions
    mt_rs = src / "widget/menu/menu_tree.rs"
    patch_once(
        mt_rs,
        """    /// The height of the menu tree
    pub(crate) height: Option<u16>,
}""",
        """    /// The height of the menu tree
    pub(crate) height: Option<u16>,
    /// MinOS HUD metadata for live menu introspection
    pub(crate) hud_meta: Option<crate::hud_bridge::HudNodeMeta>,
}""",
        "pub(crate) hud_meta:",
    )
    patch_once(
        mt_rs,
        """    pub fn new(item: impl Into<RcElementWrapper<Message>>) -> Self {
        Self {
            index: 0,
            item: item.into(),
            children: Vec::new(),
            width: None,
            height: None,
        }
    }""",
        """    pub fn new(item: impl Into<RcElementWrapper<Message>>) -> Self {
        Self {
            index: 0,
            item: item.into(),
            children: Vec::new(),
            width: None,
            height: None,
            hud_meta: None,
        }
    }""",
        "hud_meta: None,\n        }\n    }",
    )
    patch_once(
        mt_rs,
        """    pub fn with_children(
        item: impl Into<RcElementWrapper<Message>>,
        children: Vec<impl Into<MenuTree<Message>>>,
    ) -> Self {
        Self {
            index: 0,
            item: item.into(),
            children: children.into_iter().map(Into::into).collect(),
            width: None,
            height: None,
        }
    }""",
        """    pub fn with_children(
        item: impl Into<RcElementWrapper<Message>>,
        children: Vec<impl Into<MenuTree<Message>>>,
    ) -> Self {
        let hud_meta = crate::hud_bridge::take_root_label()
            .map(|label| crate::hud_bridge::HudNodeMeta::Group { label });
        Self {
            index: 0,
            item: item.into(),
            children: children.into_iter().map(Into::into).collect(),
            width: None,
            height: None,
            hud_meta,
        }
    }""",
        "take_root_label()",
    )
    patch_once(
        mt_rs,
        """    widget::button::custom(widget::text(label))
        .padding([4, 12])
        .class(theme::Button::MenuRoot)""",
        """    let label: Cow<'a, str> = label.into();
    crate::hud_bridge::record_root_label(label.as_ref());
    widget::button::custom(widget::text(label))
        .padding([4, 12])
        .class(theme::Button::MenuRoot)""",
        "record_root_label(",
    )
    patch_once(
        mt_rs,
        """    items.push(widget::text(label.into()).ellipsize(ellipsize).into());
    items.push(widget::space::horizontal().into());
    items.push(
        widget::text(key)
            .class(key_class)
            .ellipsize(ellipsize)
            .into(),
    );

    let mut button = menu_button(items);
    if enabled {
        button = button.on_press(action.message());
    }
    MenuTree::from(Element::from(button))""",
        """    let hud_label: Cow<'static, str> = label.into();
    let hud_shortcut = if key.trim().is_empty() {
        None
    } else {
        Some(key.clone())
    };
    let hud_msg_id = if enabled {
        Some(crate::hud_bridge::stash_leaf_message(action.message()))
    } else {
        None
    };
    items.push(widget::text(hud_label.clone()).ellipsize(ellipsize).into());
    items.push(widget::space::horizontal().into());
    items.push(
        widget::text(key)
            .class(key_class)
            .ellipsize(ellipsize)
            .into(),
    );

    let mut button = menu_button(items);
    if enabled {
        button = button.on_press(action.message());
    }
    let mut tree = MenuTree::from(Element::from(button));
    tree.hud_meta = Some(crate::hud_bridge::HudNodeMeta::Leaf {
        label: hud_label.into_owned(),
        shortcut: hud_shortcut,
        enabled,
        checked: checked.unwrap_or(false),
        msg_id: hud_msg_id,
    });
    tree""",
        "HudNodeMeta::Leaf",
    )
    patch_once(
        mt_rs,
        """                    trees.push(MenuTree::<Message>::with_children(
                        RcElementWrapper::new(crate::Element::from(
                            menu_button::<'static, _>(vec![
                                widget::text(l.clone())
                                    .ellipsize(iced_core::text::Ellipsize::Middle(
                                        iced_core::text::EllipsizeHeightLimit::Lines(1),
                                    ))
                                    .into(),
                                widget::space::horizontal().into(),
                                widget::icon::from_name("pan-end-symbolic")
                                    .size(16)
                                    .icon()
                                    .into(),
                            ])
                            .class(
                                // Menu folders have no on_press so they take on the disabled style by default
                                if children.is_empty() {
                                    // This will make the folder use the disabled style if it has no children
                                    theme::Button::MenuItem
                                } else {
                                    // This will make the folder use the enabled style if it has children
                                    theme::Button::MenuFolder
                                },
                            ),
                        )),
                        menu_items(key_binds, children),
                    ));""",
        """                    let mut folder_tree = MenuTree::<Message>::with_children(
                        RcElementWrapper::new(crate::Element::from(
                            menu_button::<'static, _>(vec![
                                widget::text(l.clone())
                                    .ellipsize(iced_core::text::Ellipsize::Middle(
                                        iced_core::text::EllipsizeHeightLimit::Lines(1),
                                    ))
                                    .into(),
                                widget::space::horizontal().into(),
                                widget::icon::from_name("pan-end-symbolic")
                                    .size(16)
                                    .icon()
                                    .into(),
                            ])
                            .class(
                                // Menu folders have no on_press so they take on the disabled style by default
                                if children.is_empty() {
                                    // This will make the folder use the disabled style if it has no children
                                    theme::Button::MenuItem
                                } else {
                                    // This will make the folder use the enabled style if it has children
                                    theme::Button::MenuFolder
                                },
                            ),
                        )),
                        menu_items(key_binds, children),
                    );
                    folder_tree.hud_meta = Some(crate::hud_bridge::HudNodeMeta::Group {
                        label: l.into_owned(),
                    });
                    trees.push(folder_tree);""",
        "folder_tree.hud_meta =",
    )

    # 3. src/widget/menu/menu_bar.rs: publish menu snapshot on MenuBar::new
    mb_rs = src / "widget/menu/menu_bar.rs"
    patch_once(
        mb_rs,
        """    pub fn new(menu_roots: Vec<MenuTree<Message>>) -> Self {
        let mut menu_roots = menu_roots;
        menu_roots.iter_mut().for_each(MenuTree::set_index);""",
        """    pub fn new(menu_roots: Vec<MenuTree<Message>>) -> Self {
        let mut menu_roots = menu_roots;
        menu_roots.iter_mut().for_each(MenuTree::set_index);
        crate::hud_bridge::publish_menu(&menu_roots);""",
        "publish_menu(&menu_roots)",
    )

    # 4. src/app/cosmic.rs: drain queued HUD messages & attach HUD socket subscription
    cosmic_rs = src / "app/cosmic.rs"
    patch_once(
        cosmic_rs,
        """            crate::Action::None => iced::Task::none(),""",
        """            crate::Action::None => {
                let mut tasks = Vec::new();
                for msg in crate::hud_bridge::drain_pending::<T::Message>() {
                    tasks.push(self.app.update(msg));
                }
                if tasks.is_empty() {
                    iced::Task::none()
                } else {
                    iced::Task::batch(tasks)
                }
            }""",
        "drain_pending::<T::Message>",
    )
    patch_once(
        cosmic_rs,
        """        Subscription::batch(subscriptions)""",
        """        #[cfg(unix)]
        subscriptions.push(crate::hud_bridge::subscription::<T::Message>(T::APP_ID));

        Subscription::batch(subscriptions)""",
        "hud_bridge::subscription",
    )
    print(f"libcosmic-hud: patched {libcosmic_dir}")


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: apply-libcosmic-hud.py <vendor_root> <libcosmic_hud_bridge.rs>", file=sys.stderr)
        return 2
    vendor_root = pathlib.Path(sys.argv[1])
    bridge_rs = pathlib.Path(sys.argv[2])
    dirs = find_libcosmic_dirs(vendor_root)
    if not dirs:
        print(f"libcosmic-hud: no libcosmic crate found under {vendor_root}", file=sys.stderr)
        return 1
    for d in dirs:
        patch_libcosmic(d, bridge_rs)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
