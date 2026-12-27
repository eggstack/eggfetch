//! Shared incompatibility checks for custom dialing and other routes.

use crate::error::Error;

/// One arm of the custom-dialing incompatibility ladder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CustomDialingConflict {
    /// Caller-supplied resolved destinations.
    ResolvedDestinations,
    /// Local-address or socket-option routing.
    LocalAddressOrSocketOptions,
    /// Unix-domain routing.
    UnixDomainRouting,
    /// HTTP/3.
    Http3,
    /// Built-in proxy routing.
    BuiltInProxyRouting,
}

impl CustomDialingConflict {
    /// The diagnostic for this incompatibility.
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::ResolvedDestinations => {
                "custom dialing is incompatible with caller-supplied resolved destinations"
            }
            Self::LocalAddressOrSocketOptions => {
                "custom dialing is incompatible with local-address or socket-option routing"
            }
            Self::UnixDomainRouting => "custom dialing is incompatible with Unix-domain routing",
            Self::Http3 => "custom dialing is incompatible with HTTP/3",
            Self::BuiltInProxyRouting => {
                "custom dialing is incompatible with built-in proxy routing"
            }
        }
    }

    /// The error for this incompatibility.
    pub(super) fn error(self) -> Error {
        Error::Unsupported(self.message().into())
    }
}

/// Independent routing conditions checked for custom-dialer conflicts.
#[allow(
    clippy::struct_excessive_bools,
    reason = "the ladder arms are independent routing facts; named fields keep the call sites readable"
)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct CustomDialingState {
    /// A caller-supplied resolved destination is present.
    pub(super) has_resolved_target: bool,
    /// Local-address or socket-option routing is configured.
    pub(super) has_local_address_or_socket_options: bool,
    /// Unix-domain routing is configured.
    pub(super) has_uds: bool,
    /// The client policy is HTTP/3-only.
    pub(super) is_http3_only: bool,
    /// Whether the built-in proxy route applies.
    /// `None` means no arm exists; `Some(false)` means the arm is inactive.
    pub(super) has_built_in_proxy: Option<bool>,
}

impl CustomDialingState {
    /// Build the state from a client and request hints.
    pub(super) fn for_client(
        inner: &crate::client::ClientInner,
        transport_hints: &crate::transport_hints::TransportHints,
        has_built_in_proxy: Option<bool>,
    ) -> Self {
        Self {
            has_resolved_target: transport_hints.resolved_target.is_some(),
            has_local_address_or_socket_options: inner.direct_connector_config.is_some(),
            has_uds: inner.config.uds_configured,
            #[cfg(feature = "http3")]
            is_http3_only: matches!(
                inner.config.http_version_policy,
                crate::HttpVersionPolicy::Http3Only
            ),
            #[cfg(not(feature = "http3"))]
            is_http3_only: false,
            has_built_in_proxy,
        }
    }
}

/// Return the first conflict in fixed routing precedence order.
/// The proxy check is last because it is evaluated after preparation.
pub(super) fn custom_dialing_conflict(state: CustomDialingState) -> Option<CustomDialingConflict> {
    if state.has_resolved_target {
        return Some(CustomDialingConflict::ResolvedDestinations);
    }
    if state.has_local_address_or_socket_options {
        return Some(CustomDialingConflict::LocalAddressOrSocketOptions);
    }
    if state.has_uds {
        return Some(CustomDialingConflict::UnixDomainRouting);
    }
    if state.is_http3_only {
        return Some(CustomDialingConflict::Http3);
    }
    if state.has_built_in_proxy == Some(true) {
        return Some(CustomDialingConflict::BuiltInProxyRouting);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{custom_dialing_conflict, CustomDialingConflict, CustomDialingState};

    fn state() -> CustomDialingState {
        CustomDialingState::default()
    }

    #[test]
    fn no_conflict_without_any_arm() {
        assert_eq!(custom_dialing_conflict(state()), None);
    }

    #[test]
    fn resolved_destinations_win_over_every_other_arm() {
        let mut arms = state();
        arms.has_resolved_target = true;
        arms.has_local_address_or_socket_options = true;
        arms.has_uds = true;
        arms.is_http3_only = true;
        arms.has_built_in_proxy = Some(true);
        assert_eq!(
            custom_dialing_conflict(arms),
            Some(CustomDialingConflict::ResolvedDestinations)
        );
    }

    #[test]
    fn local_address_wins_over_uds_and_http3() {
        let mut arms = state();
        arms.has_local_address_or_socket_options = true;
        arms.has_uds = true;
        arms.is_http3_only = true;
        arms.has_built_in_proxy = Some(true);
        assert_eq!(
            custom_dialing_conflict(arms),
            Some(CustomDialingConflict::LocalAddressOrSocketOptions)
        );
    }

    #[test]
    fn uds_wins_over_http3_and_built_in_proxy() {
        let mut arms = state();
        arms.has_uds = true;
        arms.is_http3_only = true;
        arms.has_built_in_proxy = Some(true);
        assert_eq!(
            custom_dialing_conflict(arms),
            Some(CustomDialingConflict::UnixDomainRouting)
        );
    }

    #[test]
    fn http3_wins_over_built_in_proxy() {
        let mut arms = state();
        arms.is_http3_only = true;
        arms.has_built_in_proxy = Some(true);
        assert_eq!(
            custom_dialing_conflict(arms),
            Some(CustomDialingConflict::Http3)
        );
    }

    #[test]
    fn built_in_proxy_is_last() {
        let mut arms = state();
        arms.has_built_in_proxy = Some(true);
        assert_eq!(
            custom_dialing_conflict(arms),
            Some(CustomDialingConflict::BuiltInProxyRouting)
        );
    }

    #[test]
    fn absent_built_in_proxy_arm_never_conflicts() {
        let mut arms = state();
        arms.has_built_in_proxy = None;
        assert_eq!(custom_dialing_conflict(arms), None);
    }

    #[test]
    fn disabled_built_in_proxy_arm_never_conflicts() {
        let mut arms = state();
        arms.has_built_in_proxy = Some(false);
        assert_eq!(custom_dialing_conflict(arms), None);
    }

    #[test]
    fn every_arm_keeps_its_own_message() {
        let messages = [
            CustomDialingConflict::ResolvedDestinations.message(),
            CustomDialingConflict::LocalAddressOrSocketOptions.message(),
            CustomDialingConflict::UnixDomainRouting.message(),
            CustomDialingConflict::Http3.message(),
            CustomDialingConflict::BuiltInProxyRouting.message(),
        ];
        for (index, message) in messages.iter().enumerate() {
            for other in &messages[index + 1..] {
                assert_ne!(message, other, "each arm keeps its own diagnostic");
            }
        }
    }
}
