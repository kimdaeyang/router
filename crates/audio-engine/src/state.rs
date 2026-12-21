use std::fmt;
use thiserror::Error;

/// Broadcast workflow state for KakaoTalk VoiceTalk routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RouterState {
    /// Pre-call with writer: Kakao <-> 2i2 Ch 1 (Writer). Mixer Ch 2 silent.
    PreCall,
    /// Broadcast ready / PFL level check: Kakao <-> 2i2 Ch 2 (Mixer). Writer Ch 1 disconnected.
    Ready,
    /// On-Air live broadcast: Kakao <-> 2i2 Ch 2 (Mixer N-1). Writer monitoring off, interlock active.
    OnAir,
    /// Post-call wrap-up with writer (entered only after OnAir safety interlock): Kakao <-> 2i2 Ch 1.
    PostCall,
}

impl RouterState {
    pub const ALL: [RouterState; 4] = [
        RouterState::PreCall,
        RouterState::Ready,
        RouterState::OnAir,
        RouterState::PostCall,
    ];

    /// Maps the workflow state to the lock-free real-time routing target.
    pub const fn route_target(self) -> RouteTarget {
        match self {
            RouterState::PreCall | RouterState::PostCall => RouteTarget::WriterCh1,
            RouterState::Ready | RouterState::OnAir => RouteTarget::MixerCh2,
        }
    }

    pub const fn label_ko(self) -> &'static str {
        match self {
            RouterState::PreCall => "사전통화 (PreCall)",
            RouterState::Ready => "방송준비 (Ready)",
            RouterState::OnAir => "방송중 (OnAir)",
            RouterState::PostCall => "방송종료 복귀 (PostCall)",
        }
    }

    pub const fn route_summary(self) -> &'static str {
        match self {
            RouterState::PreCall => "Kakao <-> 2i2 Ch 1 (작가)",
            RouterState::Ready => "Kakao <-> 2i2 Ch 2 (믹서 프리/레벨체크)",
            RouterState::OnAir => "Kakao <-> 2i2 Ch 2 (믹서 송출 / N-1)",
            RouterState::PostCall => "Kakao <-> 2i2 Ch 1 (작가 복귀)",
        }
    }
}

impl fmt::Display for RouterState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label_ko())
    }
}

/// Low-level routing destination shared atomically with real-time audio threads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RouteTarget {
    /// 2i2 In 1 / Out 1 (Writer)
    WriterCh1 = 0,
    /// 2i2 In 2 / Out 2 (Broadcast Mixer N-1)
    MixerCh2 = 1,
}

impl RouteTarget {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => RouteTarget::MixerCh2,
            _ => RouteTarget::WriterCh1,
        }
    }
}

/// One-time confirmation token required to transition from `OnAir` to `PostCall`.
/// Cannot be constructed outside `StateMachine::request_post_call_interlock`.
#[derive(Debug, PartialEq, Eq)]
pub struct InterlockToken {
    nonce: u64,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TransitionError {
    #[error("already in state {0:?}")]
    SameState(RouterState),
    #[error("transition {from:?} -> {to:?} is forbidden: {reason}")]
    Forbidden {
        from: RouterState,
        to: RouterState,
        reason: &'static str,
    },
    #[error("transition {from:?} -> {to:?} requires safety interlock confirmation")]
    InterlockRequired { from: RouterState, to: RouterState },
    #[error("safety interlock token is invalid or expired")]
    InvalidInterlockToken,
}

/// Deterministic state machine enforcing broadcast safety transitions and OnAir interlock.
#[derive(Debug, Clone)]
pub struct StateMachine {
    current: RouterState,
    pending_interlock_nonce: Option<u64>,
    next_nonce: u64,
}

impl Default for StateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl StateMachine {
    pub fn new() -> Self {
        Self {
            current: RouterState::PreCall,
            pending_interlock_nonce: None,
            next_nonce: 1,
        }
    }

    pub fn current(&self) -> RouterState {
        self.current
    }

    pub fn route_target(&self) -> RouteTarget {
        self.current.route_target()
    }

    pub fn has_pending_interlock(&self) -> bool {
        self.pending_interlock_nonce.is_some()
    }

    /// Returns whether a direct (non-interlocked) transition to `to` is allowed.
    pub fn can_transition_directly(&self, to: RouterState) -> bool {
        matches!(
            (self.current, to),
            (RouterState::PreCall, RouterState::Ready)
                | (RouterState::Ready, RouterState::PreCall)
                | (RouterState::Ready, RouterState::OnAir)
                | (RouterState::PostCall, RouterState::PreCall)
                | (RouterState::PostCall, RouterState::Ready)
        )
    }

    /// Returns whether `to` is allowed only via the safety interlock confirmation flow.
    pub fn requires_interlock(&self, to: RouterState) -> bool {
        matches!((self.current, to), (RouterState::OnAir, RouterState::PostCall))
    }

    /// Returns a human-readable reason if transitioning to `to` is disallowed.
    pub fn blocked_reason(&self, to: RouterState) -> Option<&'static str> {
        if self.current == to {
            return Some("현재 활성 상태입니다.");
        }
        if self.can_transition_directly(to) || self.requires_interlock(to) {
            return None;
        }
        match (self.current, to) {
            (RouterState::PreCall, RouterState::OnAir) => {
                Some("방송 진입 전 반드시 '방송준비(Ready)'에서 레벨을 확인해야 합니다.")
            }
            (RouterState::PreCall, RouterState::PostCall) => {
                Some("PostCall은 방송중(OnAir) 종료 시에만 진입할 수 있습니다.")
            }
            (RouterState::Ready, RouterState::PostCall) => {
                Some("방송 전 복귀는 '사전통화(PreCall)' 버튼을 사용하세요.")
            }
            (RouterState::OnAir, RouterState::PreCall)
            | (RouterState::OnAir, RouterState::Ready) => {
                Some("방송중(OnAir)에는 오조작 방지를 위해 '방송종료 복귀(PostCall)' 안전 확인을 거쳐야 합니다.")
            }
            (RouterState::PostCall, RouterState::OnAir) => {
                Some("재방송 진입 시 반드시 '방송준비(Ready)'를 거쳐야 합니다.")
            }
            _ => Some("허용되지 않는 상태 전환입니다."),
        }
    }

    /// Performs a direct state transition. Fails if interlock is required or transition is forbidden.
    pub fn transition(&mut self, to: RouterState) -> Result<RouterState, TransitionError> {
        if self.current == to {
            return Err(TransitionError::SameState(to));
        }
        if self.requires_interlock(to) {
            return Err(TransitionError::InterlockRequired {
                from: self.current,
                to,
            });
        }
        if !self.can_transition_directly(to) {
            return Err(TransitionError::Forbidden {
                from: self.current,
                to,
                reason: self.blocked_reason(to).unwrap_or("forbidden transition"),
            });
        }

        self.pending_interlock_nonce = None;
        self.current = to;
        Ok(self.current)
    }

    /// Begins the safety interlock flow for `OnAir -> PostCall`.
    pub fn request_post_call_interlock(&mut self) -> Result<InterlockToken, TransitionError> {
        if self.current != RouterState::OnAir {
            return Err(TransitionError::Forbidden {
                from: self.current,
                to: RouterState::PostCall,
                reason: self
                    .blocked_reason(RouterState::PostCall)
                    .unwrap_or("interlock only valid in OnAir"),
            });
        }
        let nonce = self.next_nonce;
        self.next_nonce = self.next_nonce.wrapping_add(1).max(1);
        self.pending_interlock_nonce = Some(nonce);
        Ok(InterlockToken { nonce })
    }

    /// Cancels an active safety interlock request without changing audio routing.
    pub fn cancel_interlock(&mut self) {
        self.pending_interlock_nonce = None;
    }

    /// Completes `OnAir -> PostCall` after user explicitly confirms the safety modal.
    pub fn confirm_post_call(
        &mut self,
        token: InterlockToken,
    ) -> Result<RouterState, TransitionError> {
        if self.current != RouterState::OnAir {
            self.pending_interlock_nonce = None;
            return Err(TransitionError::InvalidInterlockToken);
        }
        match self.pending_interlock_nonce {
            Some(expected) if expected == token.nonce => {
                self.pending_interlock_nonce = None;
                self.current = RouterState::PostCall;
                Ok(self.current)
            }
            _ => Err(TransitionError::InvalidInterlockToken),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_broadcast_lifecycle_and_route_targets() {
        let mut sm = StateMachine::new();
        assert_eq!(sm.current(), RouterState::PreCall);
        assert_eq!(sm.route_target(), RouteTarget::WriterCh1);

        // PreCall -> OnAir directly must be forbidden
        assert!(matches!(
            sm.transition(RouterState::OnAir),
            Err(TransitionError::Forbidden { .. })
        ));

        // PreCall -> Ready
        assert_eq!(sm.transition(RouterState::Ready), Ok(RouterState::Ready));
        assert_eq!(sm.route_target(), RouteTarget::MixerCh2);

        // Ready -> PreCall allowed before going live
        assert_eq!(sm.transition(RouterState::PreCall), Ok(RouterState::PreCall));
        assert_eq!(sm.transition(RouterState::Ready), Ok(RouterState::Ready));

        // Ready -> OnAir
        assert_eq!(sm.transition(RouterState::OnAir), Ok(RouterState::OnAir));
        assert_eq!(sm.route_target(), RouteTarget::MixerCh2);

        // OnAir -> PreCall / Ready forbidden
        assert!(matches!(
            sm.transition(RouterState::PreCall),
            Err(TransitionError::Forbidden { .. })
        ));
        assert!(matches!(
            sm.transition(RouterState::Ready),
            Err(TransitionError::Forbidden { .. })
        ));

        // OnAir -> PostCall without interlock rejected
        assert!(matches!(
            sm.transition(RouterState::PostCall),
            Err(TransitionError::InterlockRequired { .. })
        ));

        // Interlock flow
        let token = sm.request_post_call_interlock().unwrap();
        assert!(sm.has_pending_interlock());
        assert_eq!(sm.confirm_post_call(token), Ok(RouterState::PostCall));
        assert_eq!(sm.route_target(), RouteTarget::WriterCh1);
        assert!(!sm.has_pending_interlock());

        // PostCall -> PreCall for next caller
        assert_eq!(
            sm.transition(RouterState::PreCall),
            Ok(RouterState::PreCall)
        );
    }

    #[test]
    fn stale_or_cancelled_interlock_token_is_rejected() {
        let mut sm = StateMachine::new();
        sm.transition(RouterState::Ready).unwrap();
        sm.transition(RouterState::OnAir).unwrap();

        let token1 = sm.request_post_call_interlock().unwrap();
        let token2 = sm.request_post_call_interlock().unwrap();

        // token1 was superseded by token2
        assert_eq!(
            sm.confirm_post_call(token1),
            Err(TransitionError::InvalidInterlockToken)
        );

        // Cancel invalidates token2 as well
        sm.cancel_interlock();
        assert_eq!(
            sm.confirm_post_call(token2),
            Err(TransitionError::InvalidInterlockToken)
        );
        assert_eq!(sm.current(), RouterState::OnAir);
    }
}
