//! Router rules, order, redaction and a deterministic property test. Every
//! adapter is synthetic.

mod common;

use ce_core::route::{
    Budget, DataSensitivity, LanguageScope, LocalityPolicy, ReasonCode as R, RouteId, RoutePolicy,
};
use ce_core::semantic::Locality::{InProcess, LocalService, Remote};
use ce_route::circuit::Gate;
use ce_route::governor::{QueueState, Telemetry};
use ce_route::router::{Candidate, Conditions, Route, route};
use common::{Rng, candidate, conditions, fresh, pair, request, tag};

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

fn three() -> Vec<Candidate> {
    vec![
        candidate("a", 0, Some(InProcess)),
        candidate("b", 1, Some(LocalService)),
        candidate("c", 2, Some(Remote)),
    ]
}

fn reasons<'a>(r: &'a Route, id: &str) -> &'a [R] {
    &r.verdicts.iter().find(|v| v.adapter == id).unwrap().reasons
}

fn decide(p: &RoutePolicy) -> Route {
    route(&request(), &three(), &conditions(p))
}

#[test]
fn registration_order_decides_when_nothing_else_does() {
    let r = decide(&RoutePolicy::default());
    assert_eq!(r.selected.as_deref(), Some("a"));
    assert_eq!(r.chain, ids(&["b", "c"]));
    for id in ["a", "b", "c"] {
        assert_eq!(reasons(&r, id), [R::RegistrationOrder]);
    }
}

#[test]
fn preference_comes_before_registration_order() {
    let r = decide(&RoutePolicy {
        prefer: ids(&["c", "unregistered", "b"]),
        ..RoutePolicy::default()
    });
    assert_eq!(r.selected.as_deref(), Some("c"));
    assert_eq!(r.chain, ids(&["b", "a"]));
    assert_eq!(reasons(&r, "c"), [R::Preferred]);
    assert_eq!(reasons(&r, "a"), [R::RegistrationOrder]);
}

#[test]
fn permission_and_denial() {
    let r = decide(&RoutePolicy {
        permitted: Some(ids(&["b", "c"])),
        denied: ids(&["b"]),
        ..RoutePolicy::default()
    });
    assert_eq!(r.selected.as_deref(), Some("c"));
    assert_eq!(reasons(&r, "a"), [R::NotPermitted]);
    assert_eq!(reasons(&r, "b"), [R::Denied], "denied wins over permitted");
    let none = decide(&RoutePolicy {
        permitted: Some(vec![]),
        ..RoutePolicy::default()
    });
    assert_eq!(none.selected, None);
    assert_eq!(none.rejections(), [R::NotPermitted]);
}

#[test]
fn privacy_outranks_preference_and_an_explicit_choice() {
    for (policy, reason) in [
        (
            RoutePolicy {
                locality: LocalityPolicy::NoRemote,
                prefer: ids(&["c"]),
                ..RoutePolicy::default()
            },
            R::Locality,
        ),
        (
            RoutePolicy {
                sensitivity: DataSensitivity::Sensitive,
                prefer: ids(&["c"]),
                ..RoutePolicy::default()
            },
            R::Sensitivity,
        ),
    ] {
        let r = decide(&policy);
        assert_eq!(r.selected.as_deref(), Some("a"));
        assert_eq!(reasons(&r, "c"), [reason]);
        let mut explicit = request();
        explicit.explicit = ids(&["c"]);
        let r = route(&explicit, &three(), &conditions(&policy));
        assert_eq!(r.selected, None, "nothing takes the place of a named one");
        assert_eq!(r.rejections(), [reason]);
    }
}

#[test]
fn in_process_only_excludes_local_services_too() {
    let r = decide(&RoutePolicy {
        locality: LocalityPolicy::InProcessOnly,
        ..RoutePolicy::default()
    });
    assert_eq!(r.selected.as_deref(), Some("a"));
    assert!(r.chain.is_empty());
    assert_eq!(reasons(&r, "b"), [R::Locality]);
}

#[test]
fn an_undeclared_locality_fails_closed_where_locality_matters() {
    let cands = vec![candidate("u", 0, None)];
    let run = |p: &RoutePolicy| route(&request(), &cands, &conditions(p));
    let any = run(&RoutePolicy::default());
    assert_eq!(any.selected.as_deref(), Some("u"));
    for locality in [LocalityPolicy::NoRemote, LocalityPolicy::InProcessOnly] {
        let r = run(&RoutePolicy {
            locality,
            ..RoutePolicy::default()
        });
        assert_eq!(r.rejections(), [R::Locality]);
    }
    let r = run(&RoutePolicy {
        sensitivity: DataSensitivity::Sensitive,
        ..RoutePolicy::default()
    });
    assert_eq!(r.rejections(), [R::Sensitivity]);
    let r = run(&RoutePolicy {
        sensitivity: DataSensitivity::Personal,
        ..RoutePolicy::default()
    });
    assert_eq!(r.selected.as_deref(), Some("u"));
}

#[test]
fn remote_needs_consent_and_the_requests_permission() {
    let p = RoutePolicy {
        prefer: ids(&["c"]),
        ..RoutePolicy::default()
    };
    let no_consent = Conditions {
        remote_consent: false,
        ..conditions(&p)
    };
    let r = route(&request(), &three(), &no_consent);
    assert_eq!(r.selected.as_deref(), Some("a"));
    assert_eq!(reasons(&r, "c"), [R::NoConsent]);
    let mut local_only = request();
    local_only.remote_allowed = false;
    let r = route(&local_only, &three(), &no_consent);
    assert_eq!(reasons(&r, "c"), [R::Locality, R::NoConsent], "all of them");
}

#[test]
fn declared_capabilities_must_cover_the_request() {
    let p = RoutePolicy::default();
    let mut cands = three();
    cands[0].descriptor.languages = LanguageScope::Pairs(vec![pair("fr", "es")]);
    cands[1].descriptor.partial_input = false;
    let mut req = request();
    req.partial_input = true;
    let r = route(&req, &cands, &conditions(&p));
    assert_eq!(r.selected.as_deref(), Some("c"));
    assert_eq!(reasons(&r, "a"), [R::CapabilityMismatch]);
    assert_eq!(reasons(&r, "b"), [R::CapabilityMismatch]);
    // An open source language only needs the target.
    req.sources.clear();
    let r = route(&req, &cands, &conditions(&p));
    assert_eq!(r.selected.as_deref(), Some("a"));
    req.target = Some(tag("de"));
    let r = route(&req, &cands, &conditions(&p));
    assert_eq!(r.rejections(), [R::CapabilityMismatch]);
    // One covered expected language is enough; what is undeclared or "any"
    // is not a mismatch.
    req.target = None;
    req.partial_input = false;
    req.sources = vec![tag("de"), tag("en-GB")];
    for (scope, ok) in [
        (LanguageScope::Languages(vec![tag("en-US")]), true),
        (LanguageScope::Languages(vec![tag("ja")]), false),
        (LanguageScope::Undeclared, true),
        (LanguageScope::Any, true),
    ] {
        let mut c = candidate("x", 0, None);
        c.descriptor.languages = scope.clone();
        let r = route(&req, &[c], &conditions(&p));
        assert_eq!(r.selected.is_some(), ok, "{scope:?}");
    }
}

#[test]
fn an_open_circuit_removes_an_adapter_and_a_probe_is_never_a_mere_fallback() {
    let p = RoutePolicy::default();
    let mut cands = three();
    cands[0].gate = Gate::Blocked;
    cands[2].gate = Gate::Probe;
    let r = route(&request(), &cands, &conditions(&p));
    assert_eq!(r.selected.as_deref(), Some("b"));
    assert_eq!(reasons(&r, "a"), [R::CircuitOpen]);
    assert!(r.verdicts[2].eligible);
    assert!(r.chain.is_empty(), "the chain only holds closed circuits");
    cands[1].gate = Gate::Blocked;
    let r = route(&request(), &cands, &conditions(&p));
    assert_eq!(r.selected.as_deref(), Some("c"), "selected as a probe");
}

#[test]
fn an_explicit_list_is_the_whole_candidate_set_in_its_own_order() {
    let p = RoutePolicy {
        prefer: ids(&["a"]),
        ..RoutePolicy::default()
    };
    let mut req = request();
    req.explicit = ids(&["c", "b"]);
    let r = route(&req, &three(), &conditions(&p));
    assert_eq!(r.selected.as_deref(), Some("c"));
    assert_eq!(r.chain, ids(&["b"]));
    assert_eq!(r.verdicts.len(), 2);
    assert_eq!(reasons(&r, "c"), [R::Explicit]);
    // The named one's circuit is open: the next named one takes over.
    let mut cands = three();
    cands[2].gate = Gate::Blocked;
    let r = route(&req, &cands, &conditions(&p));
    assert_eq!(r.selected.as_deref(), Some("b"));
}

#[test]
fn named_fallbacks_replace_the_chain_but_still_need_permission() {
    let p = RoutePolicy {
        denied: ids(&["b"]),
        ..RoutePolicy::default()
    };
    let mut req = request();
    req.explicit_fallback = ids(&["c", "b", "a"]);
    let r = route(&req, &three(), &conditions(&p));
    assert_eq!(r.selected.as_deref(), Some("a"));
    assert_eq!(r.chain, ids(&["c"]), "not denied, not the selected one");
}

#[test]
fn limits_refuse() {
    let p = RoutePolicy {
        budget: Budget {
            max_concurrent: Some(2),
            ..Budget::default()
        },
        ..RoutePolicy::default()
    };
    let at = |session_workers| Conditions {
        session_workers,
        ..conditions(&p)
    };
    assert!(route(&request(), &three(), &at(1)).selected.is_some());
    let r = route(&request(), &three(), &at(2));
    assert_eq!(r.selected, None);
    assert_eq!(r.rejections(), [R::BudgetExhausted]);
    // An adapter at its own declared limit is passed over.
    let mut cands = three();
    cands[0].descriptor.limits.max_concurrent_streams = Some(1);
    cands[0].streams = 1;
    let r = route(&request(), &cands, &at(0));
    assert_eq!(r.selected.as_deref(), Some("b"));
    assert_eq!(reasons(&r, "a"), [R::BudgetExhausted]);
}

#[test]
fn telemetry_decides_only_about_the_queue_bound() {
    let p = RoutePolicy::default();
    for (queue, reason) in [
        (QueueState::Reached, R::BudgetExhausted),
        (QueueState::Unverifiable, R::TelemetryUnknown),
    ] {
        let c = Conditions {
            telemetry: Telemetry { queue, ..fresh() },
            ..conditions(&p)
        };
        let r = route(&request(), &three(), &c);
        assert_eq!(r.selected, None);
        assert_eq!(r.rejections(), [reason]);
    }
    // Unknown telemetry changes neither the order nor the choice.
    let c = Conditions {
        telemetry: Telemetry {
            age_ms: None,
            unknown: true,
            queue: QueueState::Open,
        },
        ..conditions(&p)
    };
    let r = route(&request(), &three(), &c);
    assert_eq!(r, decide(&p));
    let d = r.decision(RouteId(1), 0, &request(), &c);
    assert!(d.telemetry_unknown);
    assert_eq!(d.snapshot_age_ms, None);
}

#[test]
fn redaction_hides_every_adapter_id() {
    let p = RoutePolicy {
        denied: ids(&["b"]),
        redact_providers: true,
        ..RoutePolicy::default()
    };
    let c = conditions(&p);
    let mut cands = three();
    for (i, x) in cands.iter_mut().enumerate() {
        x.descriptor.adapter = format!("secret-vendor-{i}");
    }
    let mut p2 = p.clone();
    p2.denied = ids(&["secret-vendor-1"]);
    let c = Conditions { policy: &p2, ..c };
    let r = route(&request(), &cands, &c);
    assert_eq!(r.selected.as_deref(), Some("secret-vendor-0"));
    let d = r.decision(RouteId(1), 0, &request(), &c);
    assert_eq!(d.selected.as_deref(), Some("adapter-0"));
    assert_eq!(d.fallback_chain, ids(&["adapter-2"]));
    assert_eq!(d.candidates[1].adapter, "adapter-1");
    assert!(!format!("{d:?}").contains("secret"));
}

#[test]
fn no_candidates_is_a_refusal_without_reasons() {
    let p = RoutePolicy::default();
    let r = route(&request(), &[], &conditions(&p));
    assert_eq!((r.selected, r.chain.len()), (None, 0));
}

/// Random but reproducible requests, candidates and policies: the same
/// inputs give the same decision in any candidate order, and no selected or
/// fallback adapter ever breaks a rule.
#[test]
fn property_decisions_are_deterministic_and_never_break_a_rule() {
    let localities = [None, Some(InProcess), Some(LocalService), Some(Remote)];
    let (mut selected, mut refused) = (0, 0);
    for seed in 1..=4_000u64 {
        let mut g = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let n = g.below(6) as u32;
        let name = |i: u64| format!("m{i}");
        let cands: Vec<Candidate> = (0..n)
            .map(|i| {
                let mut c = candidate(&name(i.into()), i, localities[g.below(4) as usize]);
                c.gate = match g.below(6) {
                    0 => Gate::Blocked,
                    1 => Gate::Probe,
                    _ => Gate::Closed,
                };
                if g.chance(20) {
                    c.descriptor.languages = LanguageScope::Pairs(vec![pair("fr", "de")]);
                }
                c.descriptor.partial_input = g.chance(80);
                if g.chance(20) {
                    c.descriptor.limits.max_concurrent_streams = Some(1);
                    c.streams = g.below(2) as u32;
                }
                c
            })
            .collect();
        let mut some = |percent: u64| -> Vec<String> {
            let mut v: Vec<String> = (0..6).filter(|_| g.chance(percent)).map(name).collect();
            for i in (1..v.len()).rev() {
                v.swap(i, g.below(i as u64 + 1) as usize);
            }
            v
        };
        let (permitted, denied, prefer) = (some(80), some(10), some(40));
        let (explicit, explicit_fallback) = (some(30), some(30));
        let policy = RoutePolicy {
            permitted: g.chance(40).then_some(permitted),
            denied,
            prefer,
            locality: [
                LocalityPolicy::Any,
                LocalityPolicy::NoRemote,
                LocalityPolicy::InProcessOnly,
            ][g.below(3) as usize],
            sensitivity: [
                DataSensitivity::Ordinary,
                DataSensitivity::Personal,
                DataSensitivity::Sensitive,
            ][g.below(3) as usize],
            budget: Budget {
                max_concurrent: g.chance(20).then_some(1),
                ..Budget::default()
            },
            ..RoutePolicy::default()
        };
        let mut req = request();
        if g.chance(25) {
            req.explicit = explicit;
        } else if g.chance(25) {
            req.explicit_fallback = explicit_fallback;
        }
        req.partial_input = g.chance(20);
        req.remote_allowed = g.chance(70);
        let cond = Conditions {
            remote_consent: g.chance(50),
            session_workers: g.below(2) as u32,
            ..conditions(&policy)
        };
        let r = route(&req, &cands, &cond);
        assert_eq!(r, route(&req, &cands, &cond), "seed {seed}");
        let mut shuffled = cands.clone();
        for i in (1..shuffled.len()).rev() {
            shuffled.swap(i, g.below(i as u64 + 1) as usize);
        }
        assert_eq!(r, route(&req, &shuffled, &cond), "seed {seed}");

        for (pos, id) in r.selected.iter().chain(&r.chain).enumerate() {
            let c = cands.iter().find(|c| &c.descriptor.adapter == id).unwrap();
            let d = &c.descriptor;
            assert!(policy.permitted.as_ref().is_none_or(|p| p.contains(id)));
            assert!(!policy.denied.contains(id));
            if d.locality == Some(Remote) {
                assert!(cond.remote_consent && req.remote_allowed, "seed {seed}");
            }
            if policy.sensitivity == DataSensitivity::Sensitive {
                assert!(matches!(d.locality, Some(InProcess | LocalService)));
            }
            match policy.locality {
                LocalityPolicy::Any => {}
                LocalityPolicy::NoRemote => {
                    assert!(matches!(d.locality, Some(InProcess | LocalService)));
                }
                LocalityPolicy::InProcessOnly => assert_eq!(d.locality, Some(InProcess)),
            }
            assert_ne!(c.gate, Gate::Blocked);
            assert!(pos == 0 || c.gate == Gate::Closed);
            assert!(!req.partial_input || d.partial_input);
            if policy.budget.max_concurrent == Some(1) {
                assert_eq!(cond.session_workers, 0);
            }
            if !req.explicit.is_empty() {
                assert!(req.explicit.contains(id));
            }
        }
        if let Some(s) = &r.selected {
            selected += 1;
            assert!(!r.chain.contains(s));
        } else {
            refused += 1;
            assert!(r.chain.is_empty());
            assert!(r.verdicts.iter().all(|v| !v.eligible));
        }
        for v in &r.verdicts {
            assert!(!v.reasons.is_empty(), "every verdict says why");
        }
        // Denying the selected adapter never makes a rejected one eligible.
        if let Some(s) = &r.selected {
            let mut tighter = policy.clone();
            if !tighter.denied.contains(s) {
                tighter.denied.push(s.clone());
            }
            let t = route(
                &req,
                &cands,
                &Conditions {
                    policy: &tighter,
                    ..cond
                },
            );
            for (a, b) in r.verdicts.iter().zip(&t.verdicts) {
                assert!(a.eligible || !b.eligible, "seed {seed}");
            }
            assert_ne!(t.selected.as_ref(), Some(s));
        }
    }
    assert!(selected > 500 && refused > 500, "{selected}/{refused}");
}
