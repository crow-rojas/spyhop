// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! User lookups from `/etc/passwd`, without NSS.

/// A local account: (uid, gid).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Account {
    pub uid: u32,
    pub gid: u32,
}

/// Finds `user` in a passwd-format text.
pub fn find(passwd: &str, user: &str) -> Option<Account> {
    passwd.lines().find_map(|line| {
        let mut f = line.split(':');
        if f.next()? != user {
            return None;
        }
        let _password = f.next()?;
        Some(Account {
            uid: f.next()?.parse().ok()?,
            gid: f.next()?.parse().ok()?,
        })
    })
}

/// Looks `user` up in `/etc/passwd`. Accounts that exist only in NSS (LDAP, ...) are not found.
pub fn lookup(user: &str) -> Option<Account> {
    find(&std::fs::read_to_string("/etc/passwd").ok()?, user)
}

/// The effective uid of this process.
pub fn effective_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_accounts() {
        let passwd =
            "root:x:0:0:root:/root:/bin/bash\nyou:x:1000:1000:You,,,:/home/you:/bin/bash\n";
        assert_eq!(
            find(passwd, "you"),
            Some(Account {
                uid: 1000,
                gid: 1000
            })
        );
        assert_eq!(find(passwd, "root"), Some(Account { uid: 0, gid: 0 }));
        assert_eq!(find(passwd, "yo"), None);
        assert_eq!(find("broken:x:abc:1\n", "broken"), None);
    }
}
