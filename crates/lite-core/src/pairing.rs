// LANSyncBox Lite 配对校验码会话
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::time::{Duration, Instant};

use rand::Rng;

use crate::identity::constant_time_eq;

/// 一轮连接向导周期内的 4 位校验码。
///
/// 校验码只在当前向导会话内有效：向导关闭/取消即 `invalidate`，
/// 校验成功一次后立即作废；连续失败达到上限也会作废。
#[derive(Debug, Clone)]
pub struct PairingSession {
    code: String,
    expires_at: Instant,
    used: bool,
    attempts: u32,
    max_attempts: u32,
}

impl PairingSession {
    pub fn new(ttl: Duration) -> Self {
        Self::with_max_attempts(ttl, 5)
    }

    pub fn with_max_attempts(ttl: Duration, max_attempts: u32) -> Self {
        let code = format!("{:04}", rand::thread_rng().gen_range(0..10_000));
        Self {
            code,
            expires_at: Instant::now() + ttl,
            used: false,
            attempts: 0,
            max_attempts: max_attempts.max(1),
        }
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn is_active(&self) -> bool {
        !self.used && Instant::now() < self.expires_at && self.attempts < self.max_attempts
    }

    pub fn remaining(&self) -> Duration {
        self.expires_at.saturating_duration_since(Instant::now())
    }

    /// 校验一次；成功后校验码立即作废，失败累计次数。
    pub fn verify(&mut self, input: &str) -> bool {
        if !self.is_active() {
            return false;
        }
        let input = input.trim().as_bytes();
        let ok = input.len() == 4
            && input.iter().all(|b| b.is_ascii_digit())
            && constant_time_eq(input, self.code.as_bytes());
        if ok {
            self.used = true;
        } else {
            self.attempts += 1;
        }
        ok
    }

    /// 向导关闭、取消或配对完成后调用。
    pub fn invalidate(&mut self) {
        self.used = true;
        self.attempts = self.max_attempts;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_four_digits_and_single_use() {
        let mut session = PairingSession::new(Duration::from_secs(60));
        assert_eq!(session.code().len(), 4);
        assert!(session.code().bytes().all(|b| b.is_ascii_digit()));
        let code = session.code().to_string();
        assert!(session.verify(&code));
        assert!(!session.is_active());
        assert!(!session.verify(&code));
    }

    #[test]
    fn wrong_attempts_invalidate_session() {
        let mut session = PairingSession::with_max_attempts(Duration::from_secs(60), 3);
        let wrong = if session.code() == "0000" {
            "0001"
        } else {
            "0000"
        };
        assert!(!session.verify(wrong));
        assert!(!session.verify(wrong));
        assert!(session.is_active());
        assert!(!session.verify(wrong));
        assert!(!session.is_active());
        let code = session.code().to_string();
        assert!(!session.verify(&code));
    }

    #[test]
    fn closed_wizard_invalidates_and_expiry_works() {
        let mut session = PairingSession::new(Duration::from_secs(60));
        let code = session.code().to_string();
        session.invalidate();
        assert!(!session.verify(&code));

        let mut expired = PairingSession::new(Duration::ZERO);
        let code = expired.code().to_string();
        assert!(!expired.is_active());
        assert!(!expired.verify(&code));
    }
}
