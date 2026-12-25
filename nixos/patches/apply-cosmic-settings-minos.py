#!/usr/bin/env python3
"""Embed the native MinOS & UXP page (`cosmic-settings minos`) into upstream `cosmic-settings`."""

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


def main() -> int:
    if len(sys.argv) != 3:
        print(
            "usage: apply-cosmic-settings-minos.py <cosmic_settings_app_dir> <cosmic_settings_minos_page.rs>",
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

    print(f"cosmic-settings-minos: embedded MinOS & UXP page in {root}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
