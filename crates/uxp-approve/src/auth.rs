//! Checks a user's password before the console does something destructive.
//!
//! PAM covers both kinds of account: `systemd-homed` ones on installed machines and plain ones in
//! VMs. The caller is the root ops daemon, so the console cannot skip the check.

use crate::protocol::Secret;
use std::time::{Duration, Instant};

pub const PAM_SERVICE: &str = "uxp-approve-verify";
const MAX_FAILURES: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(60);
const PAM_TIMEOUT: Duration = Duration::from_secs(40);

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    WrongPassword,
    /// Too many wrong ones; seconds left.
    Wait(u64),
    /// The check itself failed.
    Unavailable(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPassword => f.write_str("Wrong password. Try again."),
            Self::Wait(s) => write!(f, "Too many wrong passwords. Try again in {s} seconds."),
            Self::Unavailable(e) => write!(f, "The password could not be checked: {e}"),
        }
    }
}

/// Counts wrong passwords across all connections.
#[derive(Debug, Default)]
pub struct Attempts {
    failures: u32,
    locked_until: Option<Instant>,
}

impl Attempts {
    fn wait(&mut self, now: Instant) -> Option<u64> {
        let until = self.locked_until?;
        if now >= until {
            *self = Self::default();
            return None;
        }
        Some((until - now).as_secs() + 1)
    }

    fn failed(&mut self, now: Instant) {
        self.failures += 1;
        if self.failures >= MAX_FAILURES {
            self.locked_until = Some(now + LOCKOUT);
        }
    }
}

/// One check at a time, so that parallel guesses are counted too.
static ATTEMPTS: tokio::sync::Mutex<Attempts> = tokio::sync::Mutex::const_new(Attempts {
    failures: 0,
    locked_until: None,
});

pub async fn verify(user: String, password: Secret) -> Result<(), Refusal> {
    let mut attempts = ATTEMPTS.lock().await;
    if let Some(seconds) = attempts.wait(Instant::now()) {
        return Err(Refusal::Wait(seconds));
    }
    let check = tokio::task::spawn_blocking(move || pam_check(PAM_SERVICE, &user, &password));
    let result = match tokio::time::timeout(PAM_TIMEOUT, check).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(Refusal::Unavailable("the check stopped".into())),
        Err(_) => Err(Refusal::Unavailable("no answer from the account service".into())),
    };
    match result {
        Ok(()) => *attempts = Attempts::default(),
        Err(Refusal::WrongPassword) => attempts.failed(Instant::now()),
        Err(_) => {}
    }
    result
}

#[cfg(target_os = "linux")]
fn pam_check(service: &str, user: &str, password: &Secret) -> Result<(), Refusal> {
    use std::ffi::{CStr, CString};
    use zeroize::Zeroizing;

    let bad = |_| Refusal::WrongPassword;
    let service = CString::new(service).map_err(bad)?;
    let user = CString::new(user).map_err(bad)?;
    // Reserved, so that adding the end marker leaves no copy behind.
    let mut bytes = Zeroizing::new(Vec::with_capacity(password.expose().len() + 1));
    bytes.extend_from_slice(password.expose().as_bytes());
    if bytes.is_empty() || bytes.contains(&0) {
        return Err(Refusal::WrongPassword);
    }
    bytes.push(0);

    let mut answer = pam::Answer {
        password: &bytes,
        given: false,
    };
    let conv = pam::Conv {
        conv: pam::converse,
        appdata: (&raw mut answer).cast(),
    };
    let mut handle = std::ptr::null_mut();
    // SAFETY: the strings, `conv` and `answer` outlive the handle, which ends below.
    unsafe {
        let started = pam::pam_start(service.as_ptr(), user.as_ptr(), &conv, &mut handle);
        if started != pam::SUCCESS {
            return Err(Refusal::Unavailable(format!("PAM error {started}")));
        }
        let mut status = pam::pam_authenticate(handle, pam::DISALLOW_NULL_AUTHTOK);
        if status == pam::SUCCESS {
            status = match pam::pam_acct_mgmt(handle, 0) {
                // The password is right, it only has to be changed at the next login.
                pam::NEW_AUTHTOK_REQD => pam::SUCCESS,
                other => other,
            };
        }
        let result = match status {
            pam::SUCCESS => Ok(()),
            // `converse` refuses to answer twice, which is how a module that asks again ends.
            pam::AUTH_ERR | pam::MAXTRIES | pam::CONV_ERR | pam::AUTHTOK_ERR => {
                Err(Refusal::WrongPassword)
            }
            other => {
                let text = pam::pam_strerror(handle, other);
                let text = if text.is_null() {
                    format!("PAM error {other}")
                } else {
                    CStr::from_ptr(text).to_string_lossy().into_owned()
                };
                Err(Refusal::Unavailable(text))
            }
        };
        pam::pam_end(handle, status);
        result
    }
}

#[cfg(not(target_os = "linux"))]
fn pam_check(_: &str, _: &str, _: &Secret) -> Result<(), Refusal> {
    Err(Refusal::Unavailable("only on MinOS".into()))
}

/// The few parts of libpam that are needed (values from `security/_pam_types.h`).
#[cfg(target_os = "linux")]
mod pam {
    use libc::{c_char, c_int, c_void};

    pub const SUCCESS: c_int = 0;
    const BUF_ERR: c_int = 5;
    pub const AUTH_ERR: c_int = 7;
    pub const MAXTRIES: c_int = 11;
    pub const NEW_AUTHTOK_REQD: c_int = 12;
    pub const CONV_ERR: c_int = 19;
    pub const AUTHTOK_ERR: c_int = 20;
    pub const DISALLOW_NULL_AUTHTOK: c_int = 1;
    const PROMPT_ECHO_OFF: c_int = 1;
    const PROMPT_ECHO_ON: c_int = 2;

    pub enum Handle {}
    #[repr(C)]
    pub struct Message {
        style: c_int,
        text: *const c_char,
    }
    #[repr(C)]
    pub struct Response {
        text: *mut c_char,
        code: c_int,
    }
    #[repr(C)]
    pub struct Conv {
        pub conv: extern "C" fn(
            c_int,
            *mut *const Message,
            *mut *mut Response,
            *mut c_void,
        ) -> c_int,
        pub appdata: *mut c_void,
    }

    #[link(name = "pam")]
    unsafe extern "C" {
        pub fn pam_start(
            service: *const c_char,
            user: *const c_char,
            conv: *const Conv,
            handle: *mut *mut Handle,
        ) -> c_int;
        pub fn pam_authenticate(handle: *mut Handle, flags: c_int) -> c_int;
        pub fn pam_acct_mgmt(handle: *mut Handle, flags: c_int) -> c_int;
        pub fn pam_end(handle: *mut Handle, status: c_int) -> c_int;
        pub fn pam_strerror(handle: *mut Handle, status: c_int) -> *const c_char;
    }

    pub struct Answer<'a> {
        /// Ends in NUL.
        pub password: &'a [u8],
        pub given: bool,
    }

    /// Gives the password once. `pam_systemd_home` asks again after a wrong one.
    pub extern "C" fn converse(
        count: c_int,
        messages: *mut *const Message,
        responses: *mut *mut Response,
        appdata: *mut c_void,
    ) -> c_int {
        let Ok(count) = usize::try_from(count) else {
            return CONV_ERR;
        };
        if count == 0 || count > 32 {
            return CONV_ERR;
        }
        // SAFETY: PAM passes `count` messages and the `Answer` given to `pam_start`. It frees the
        // responses with free(), so they come from calloc() and strdup().
        unsafe {
            let answer = &mut *appdata.cast::<Answer>();
            let styles = (0..count).map(|i| (**messages.add(i)).style);
            let prompts = styles
                .clone()
                .filter(|s| matches!(*s, PROMPT_ECHO_OFF | PROMPT_ECHO_ON))
                .count();
            if prompts > 1 || (prompts == 1 && answer.given) {
                return CONV_ERR;
            }
            let out = libc::calloc(count, size_of::<Response>()).cast::<Response>();
            if out.is_null() {
                return BUF_ERR;
            }
            for (i, style) in styles.enumerate() {
                if matches!(style, PROMPT_ECHO_OFF | PROMPT_ECHO_ON) {
                    let copy = libc::strdup(answer.password.as_ptr().cast());
                    if copy.is_null() {
                        libc::free(out.cast());
                        return BUF_ERR;
                    }
                    (*out.add(i)).text = copy;
                    answer.given = true;
                }
            }
            *responses = out;
        }
        SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_after_too_many_wrong_passwords() {
        let start = Instant::now();
        let mut a = Attempts::default();
        for _ in 0..MAX_FAILURES - 1 {
            a.failed(start);
        }
        assert_eq!(a.wait(start), None);
        a.failed(start);
        assert!(a.wait(start).is_some_and(|s| s >= 60));
        assert_eq!(a.wait(start + LOCKOUT), None);
        assert_eq!(a.failures, 0);
    }
}
