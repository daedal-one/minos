// SPDX-License-Identifier: GPL-3.0-only
//
//! Password change of systemd-homed accounts for the Users page.
//!
//! AccountsService refuses it: the password also encrypts the home, so homed needs the current one
//! to change it.

#[zbus::proxy(
    interface = "org.freedesktop.home1.Manager",
    default_service = "org.freedesktop.home1",
    default_path = "/org/freedesktop/home1",
    gen_blocking = false
)]
trait Homed {
    /// Name, state, GID, real name, home directory, shell and object path.
    #[zbus(name = "GetHomeByUID")]
    #[allow(clippy::type_complexity)]
    fn get_home_by_uid(
        &self,
        uid: u32,
    ) -> zbus::Result<(
        String,
        String,
        u32,
        String,
        String,
        String,
        zbus::zvariant::OwnedObjectPath,
    )>;

    // homed lets users change their own password; for others it asks for an administrator.
    #[zbus(allow_interactive_auth)]
    fn change_password_home(
        &self,
        user_name: &str,
        new_secret: &str,
        old_secret: &str,
    ) -> zbus::Result<()>;
}

async fn user_name(homed: &HomedProxy<'_>, uid: u64) -> zbus::Result<String> {
    let uid = u32::try_from(uid).map_err(|why| zbus::Error::Failure(why.to_string()))?;
    Ok(homed.get_home_by_uid(uid).await?.0)
}

pub async fn is_homed(conn: &zbus::Connection, uid: u64) -> bool {
    match HomedProxy::new(conn).await {
        Ok(homed) => user_name(&homed, uid).await.is_ok(),
        Err(_) => false,
    }
}

pub async fn change_password(
    conn: &zbus::Connection,
    uid: u64,
    current: &str,
    new: &str,
) -> zbus::Result<()> {
    let homed = HomedProxy::new(conn).await?;
    let name = user_name(&homed, uid).await?;
    homed
        .change_password_home(&name, &secret(new), &secret(current))
        .await
}

fn secret(password: &str) -> String {
    serde_json::json!({ "password": [password] }).to_string()
}

pub fn error_text(why: &zbus::Error) -> String {
    let name = match why {
        zbus::Error::MethodError(name, ..) => name.as_str(),
        _ => "",
    };
    match name.strip_prefix("org.freedesktop.home1.") {
        Some("BadPassword" | "BadPasswordAndNoToken") => fl!("password-error", "current"),
        Some("LowPasswordQuality") => fl!("password-error", "weak"),
        Some("AuthenticationLimitHit") => fl!("password-error", "limit"),
        _ => fl!("password-error"),
    }
}
