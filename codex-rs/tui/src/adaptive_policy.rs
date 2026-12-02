//! Pure deterministic routing for the D&D Bros adaptive effort ladder.
//!
//! This module deliberately has no TUI, session, event, or runtime dependencies. Callers decide
//! whether escalation is authorized; this policy only identifies the next legal route.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveFamily {
    Luna,
    Sol,
    Sol61,
    Astra,
    Sol62,
    Astra62,
}

impl AdaptiveFamily {
    pub(crate) fn uses_gpt62(self) -> bool {
        matches!(self, Self::Sol62 | Self::Astra62)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveEffort {
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AdaptiveRoute {
    pub(crate) family: AdaptiveFamily,
    pub(crate) effort: AdaptiveEffort,
}

impl AdaptiveRoute {
    pub(crate) fn for_preference(mut self, preference: Option<AdaptiveFamily>) -> Self {
        if preference.is_some_and(AdaptiveFamily::uses_gpt62) {
            self.family = match self.family {
                AdaptiveFamily::Sol | AdaptiveFamily::Sol61 => AdaptiveFamily::Sol62,
                AdaptiveFamily::Astra => AdaptiveFamily::Astra62,
                family => family,
            };
        }
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveTransition {
    EscalateEffort(AdaptiveRoute),
    EscalateModel(AdaptiveRoute),
    Blocked,
    InvalidState,
}

/// A normalized, typed attempt result supplied by a trusted runtime or controller producer.
///
/// Ordinary assistant prose and tool output are deliberately absent from this type, so they
/// cannot independently authorize retrying or spending stronger compute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveOutcomeSignal {
    Completed,
    Failed,
    Failure(AdaptiveFailureKind),
    UserInterrupted,
    ReadyForOwnerQa,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveFailureKind {
    Capability,
    TransientInfrastructure,
    Authentication,
    Quota,
    Environment,
    Permission,
    Dependency,
    ModelUnavailable,
    OwnerDecision,
    AuthorizationOrScope,
    UserInterrupted,
    ReadyForOwnerQa,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveOutcome {
    Unknown,
    UserInterrupted,
    ReadyForOwnerQa,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdaptiveClassification {
    PassToOwnerQa,
    RetrySameLevel,
    EscalationEligible,
    Blocked,
    UserInterrupted,
    NoDecision,
}

pub(crate) fn classify_outcome(signal: AdaptiveOutcomeSignal) -> AdaptiveClassification {
    match signal {
        AdaptiveOutcomeSignal::Completed => AdaptiveClassification::NoDecision,
        AdaptiveOutcomeSignal::Failed => AdaptiveClassification::Blocked,
        AdaptiveOutcomeSignal::UserInterrupted
        | AdaptiveOutcomeSignal::Failure(AdaptiveFailureKind::UserInterrupted) => {
            AdaptiveClassification::UserInterrupted
        }
        AdaptiveOutcomeSignal::ReadyForOwnerQa
        | AdaptiveOutcomeSignal::Failure(AdaptiveFailureKind::ReadyForOwnerQa) => {
            AdaptiveClassification::PassToOwnerQa
        }
        AdaptiveOutcomeSignal::Failure(AdaptiveFailureKind::Capability) => {
            AdaptiveClassification::EscalationEligible
        }
        AdaptiveOutcomeSignal::Failure(AdaptiveFailureKind::TransientInfrastructure) => {
            AdaptiveClassification::RetrySameLevel
        }
        AdaptiveOutcomeSignal::Failure(
            AdaptiveFailureKind::Authentication
            | AdaptiveFailureKind::Quota
            | AdaptiveFailureKind::Environment
            | AdaptiveFailureKind::Permission
            | AdaptiveFailureKind::Dependency
            | AdaptiveFailureKind::ModelUnavailable
            | AdaptiveFailureKind::OwnerDecision
            | AdaptiveFailureKind::AuthorizationOrScope
            | AdaptiveFailureKind::Unknown,
        ) => AdaptiveClassification::Blocked,
    }
}

/// Every adaptive run starts on Luna Low. `starting_family` is retained as preference metadata,
/// but it does not bypass the cheap first attempt.
pub(crate) fn initial_route(_starting_family: AdaptiveFamily) -> AdaptiveRoute {
    route(AdaptiveFamily::Luna, AdaptiveEffort::Low)
}

/// Advance through the automatic ladder for the selected model generation.
pub(crate) fn next_route(
    starting_family: AdaptiveFamily,
    current_route: AdaptiveRoute,
) -> AdaptiveTransition {
    let ladder = route_ladder(starting_family);
    let Some(current_index) = ladder.iter().position(|route| *route == current_route) else {
        return AdaptiveTransition::InvalidState;
    };

    let Some(next_route) = ladder.get(current_index + 1).copied() else {
        return AdaptiveTransition::Blocked;
    };

    if next_route.family == current_route.family {
        AdaptiveTransition::EscalateEffort(next_route)
    } else {
        AdaptiveTransition::EscalateModel(next_route)
    }
}

/// Returns the stronger of two legal automatic routes. Lifecycle re-entry uses this to restore the
/// complexity floor without discarding a stronger route already justified by trusted pressure.
pub(crate) fn stronger_route(first: AdaptiveRoute, second: AdaptiveRoute) -> Option<AdaptiveRoute> {
    let family = if first.family.uses_gpt62() {
        first.family
    } else {
        second.family
    };
    let ladder = route_ladder(family);
    let first = first.for_preference(Some(family));
    let second = second.for_preference(Some(family));
    let first_index = ladder.iter().position(|route| *route == first)?;
    let second_index = ladder.iter().position(|route| *route == second)?;
    Some(if first_index >= second_index {
        first
    } else {
        second
    })
}

fn route_ladder(family: AdaptiveFamily) -> &'static [AdaptiveRoute] {
    if family.uses_gpt62() {
        &GPT62_AUTOMATIC_LADDER
    } else {
        &AUTOMATIC_LADDER
    }
}

/// The automatic ladder ends at Astra Max. Ultra remains separately gated and is not part of this
/// ladder.
const AUTOMATIC_LADDER: [AdaptiveRoute; 14] = [
    route(AdaptiveFamily::Luna, AdaptiveEffort::Low),
    route(AdaptiveFamily::Luna, AdaptiveEffort::Medium),
    route(AdaptiveFamily::Luna, AdaptiveEffort::High),
    route(AdaptiveFamily::Sol, AdaptiveEffort::Low),
    route(AdaptiveFamily::Sol, AdaptiveEffort::Medium),
    route(AdaptiveFamily::Sol, AdaptiveEffort::High),
    route(AdaptiveFamily::Sol61, AdaptiveEffort::Low),
    route(AdaptiveFamily::Sol61, AdaptiveEffort::Medium),
    route(AdaptiveFamily::Sol61, AdaptiveEffort::High),
    route(AdaptiveFamily::Astra, AdaptiveEffort::Low),
    route(AdaptiveFamily::Astra, AdaptiveEffort::Medium),
    route(AdaptiveFamily::Astra, AdaptiveEffort::High),
    route(AdaptiveFamily::Astra, AdaptiveEffort::XHigh),
    route(AdaptiveFamily::Astra, AdaptiveEffort::Max),
];

const GPT62_AUTOMATIC_LADDER: [AdaptiveRoute; 11] = [
    route(AdaptiveFamily::Luna, AdaptiveEffort::Low),
    route(AdaptiveFamily::Luna, AdaptiveEffort::Medium),
    route(AdaptiveFamily::Luna, AdaptiveEffort::High),
    route(AdaptiveFamily::Sol62, AdaptiveEffort::Low),
    route(AdaptiveFamily::Sol62, AdaptiveEffort::Medium),
    route(AdaptiveFamily::Sol62, AdaptiveEffort::High),
    route(AdaptiveFamily::Astra62, AdaptiveEffort::Low),
    route(AdaptiveFamily::Astra62, AdaptiveEffort::Medium),
    route(AdaptiveFamily::Astra62, AdaptiveEffort::High),
    route(AdaptiveFamily::Astra62, AdaptiveEffort::XHigh),
    route(AdaptiveFamily::Astra62, AdaptiveEffort::Max),
];

const fn route(family: AdaptiveFamily, effort: AdaptiveEffort) -> AdaptiveRoute {
    AdaptiveRoute { family, effort }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn gpt62_preference_escalates_on_the_gpt62_ladder() {
        use AdaptiveFamily::Astra62;
        use AdaptiveFamily::Sol62;
        use AdaptiveTransition::EscalateModel;

        assert_eq!(initial_route(Astra62), LUNA_LOW);
        assert_eq!(
            next_route(Astra62, LUNA_HIGH),
            EscalateModel(route(Sol62, AdaptiveEffort::Low)),
        );
        assert_eq!(
            next_route(Sol62, route(Sol62, AdaptiveEffort::High)),
            EscalateModel(route(Astra62, AdaptiveEffort::Low)),
        );
        assert_eq!(
            stronger_route(route(Sol62, AdaptiveEffort::High), SOL61_LOW),
            Some(route(Sol62, AdaptiveEffort::High)),
        );
        assert_eq!(
            next_route(Astra62, route(Astra62, AdaptiveEffort::Max)),
            AdaptiveTransition::Blocked,
        );
        assert_eq!(
            next_route(Astra62, SOL61_LOW),
            AdaptiveTransition::InvalidState,
        );
        assert_eq!(
            next_route(AdaptiveFamily::Astra, LUNA_HIGH),
            EscalateModel(SOL_LOW)
        );
    }

    const LUNA_LOW: AdaptiveRoute = route(AdaptiveFamily::Luna, AdaptiveEffort::Low);
    const LUNA_MEDIUM: AdaptiveRoute = route(AdaptiveFamily::Luna, AdaptiveEffort::Medium);
    const LUNA_HIGH: AdaptiveRoute = route(AdaptiveFamily::Luna, AdaptiveEffort::High);
    const SOL_LOW: AdaptiveRoute = route(AdaptiveFamily::Sol, AdaptiveEffort::Low);
    const SOL_MEDIUM: AdaptiveRoute = route(AdaptiveFamily::Sol, AdaptiveEffort::Medium);
    const SOL_HIGH: AdaptiveRoute = route(AdaptiveFamily::Sol, AdaptiveEffort::High);
    const SOL61_LOW: AdaptiveRoute = route(AdaptiveFamily::Sol61, AdaptiveEffort::Low);
    const SOL61_MEDIUM: AdaptiveRoute = route(AdaptiveFamily::Sol61, AdaptiveEffort::Medium);
    const SOL61_HIGH: AdaptiveRoute = route(AdaptiveFamily::Sol61, AdaptiveEffort::High);
    const ASTRA_LOW: AdaptiveRoute = route(AdaptiveFamily::Astra, AdaptiveEffort::Low);
    const ASTRA_MEDIUM: AdaptiveRoute = route(AdaptiveFamily::Astra, AdaptiveEffort::Medium);
    const ASTRA_HIGH: AdaptiveRoute = route(AdaptiveFamily::Astra, AdaptiveEffort::High);
    const ASTRA_XHIGH: AdaptiveRoute = route(AdaptiveFamily::Astra, AdaptiveEffort::XHigh);
    const ASTRA_MAX: AdaptiveRoute = route(AdaptiveFamily::Astra, AdaptiveEffort::Max);

    #[test]
    fn every_preference_starts_at_luna_low() {
        for family in [
            AdaptiveFamily::Luna,
            AdaptiveFamily::Sol,
            AdaptiveFamily::Sol61,
            AdaptiveFamily::Astra,
        ] {
            assert_eq!(initial_route(family), LUNA_LOW);
        }
    }

    #[test]
    fn automatic_ladder_is_exact_for_every_preference() {
        let transitions = [
            (LUNA_LOW, AdaptiveTransition::EscalateEffort(LUNA_MEDIUM)),
            (LUNA_MEDIUM, AdaptiveTransition::EscalateEffort(LUNA_HIGH)),
            (LUNA_HIGH, AdaptiveTransition::EscalateModel(SOL_LOW)),
            (SOL_LOW, AdaptiveTransition::EscalateEffort(SOL_MEDIUM)),
            (SOL_MEDIUM, AdaptiveTransition::EscalateEffort(SOL_HIGH)),
            (SOL_HIGH, AdaptiveTransition::EscalateModel(SOL61_LOW)),
            (SOL61_LOW, AdaptiveTransition::EscalateEffort(SOL61_MEDIUM)),
            (SOL61_MEDIUM, AdaptiveTransition::EscalateEffort(SOL61_HIGH)),
            (SOL61_HIGH, AdaptiveTransition::EscalateModel(ASTRA_LOW)),
            (ASTRA_LOW, AdaptiveTransition::EscalateEffort(ASTRA_MEDIUM)),
            (ASTRA_MEDIUM, AdaptiveTransition::EscalateEffort(ASTRA_HIGH)),
            (ASTRA_HIGH, AdaptiveTransition::EscalateEffort(ASTRA_XHIGH)),
            (ASTRA_XHIGH, AdaptiveTransition::EscalateEffort(ASTRA_MAX)),
            (ASTRA_MAX, AdaptiveTransition::Blocked),
        ];

        for preference in [
            AdaptiveFamily::Luna,
            AdaptiveFamily::Sol,
            AdaptiveFamily::Sol61,
            AdaptiveFamily::Astra,
        ] {
            for (current_route, expected) in transitions {
                assert_eq!(next_route(preference, current_route), expected);
            }
        }
    }

    #[test]
    fn all_phase_one_routes_belong_to_the_single_automatic_ladder() {
        for route in AUTOMATIC_LADDER {
            assert!(AUTOMATIC_LADDER.contains(&route));
        }
    }

    #[test]
    fn no_transition_decreases_family_or_same_family_effort() {
        for (current_route, expected_route) in
            AUTOMATIC_LADDER.iter().zip(AUTOMATIC_LADDER.iter().skip(1))
        {
            match next_route(AdaptiveFamily::Luna, *current_route) {
                AdaptiveTransition::EscalateEffort(next_route)
                | AdaptiveTransition::EscalateModel(next_route) => {
                    assert_eq!(next_route, *expected_route);
                }
                transition => panic!("expected a route transition, got {transition:?}"),
            }
        }
    }

    #[test]
    fn repeated_calls_are_deterministic() {
        assert_eq!(
            next_route(AdaptiveFamily::Astra, SOL_HIGH),
            next_route(AdaptiveFamily::Astra, SOL_HIGH)
        );
    }

    #[test]
    fn stronger_route_preserves_existing_justified_pressure() {
        assert_eq!(stronger_route(LUNA_LOW, SOL_MEDIUM), Some(SOL_MEDIUM));
        assert_eq!(stronger_route(ASTRA_LOW, SOL_MEDIUM), Some(ASTRA_LOW));
        assert_eq!(
            stronger_route(
                AdaptiveRoute {
                    family: AdaptiveFamily::Sol,
                    effort: AdaptiveEffort::XHigh,
                },
                SOL_MEDIUM,
            ),
            None
        );
    }
}
