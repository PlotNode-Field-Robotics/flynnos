//! FT-466 end to end below the HTTP layer: a real Portal sign-in and step-up
//! (the software authenticator stands in for Face ID), the real runner and
//! TRON with the default plugins. Synthetic data only.

/// Forgetting a file (FT-1554).
mod forget_tests;

use super::*;
use disc_store_file::MemStore;
use flynnos_auth::portal_session::{
    AssertionAnswer, LinkKind, OwnerPath, Portal, PortalConfig, PortalPrincipal, PortalState,
    RegistrationAnswer, RequestCreds,
};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use flynnos_webauthn::synth::{Authenticator, Fmt};
use flynnos_webauthn::{RelyingParty, b64};

const NOW: i64 = 1_800_000_000_000;
const ADDR: &str = "192.0.2.10";

fn rp() -> RelyingParty {
    RelyingParty::new("portal.example.test", "https://portal.example.test").unwrap()
}

struct Rig {
    cmds: TronCommands<MemStore>,
    portal: Portal,
    st: PortalState,
    rng: flynnos_auth::CounterRng,
    phone: Authenticator,
    me: PortalPrincipal,
}

// the file is a `#[cfg(test)]` module of portal.rs, but TRON's one-writer
// scan reads each file alone, so the kernel boot is marked here too
#[cfg(test)]
fn rig() -> Rig {
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
        TronConfig::default(),
        Arc::new(ManualClock::new(NOW)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let core = Core::new(
        Arc::new(tron),
        flynnos_mcp::Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    );
    let mut portal = Portal::new(
        PortalConfig::new(rp()),
        &flynnos_auth::CounterRng::default(),
    );
    let mut st = PortalState::default();
    let rng = flynnos_auth::CounterRng::default();
    let phone = Authenticator::ed25519(1, b"phone-credential-id-0001");
    let link = portal
        .mint_enrol_link(
            &OwnerPath::from_local_owner_cli(),
            &mut st,
            &rng,
            LinkKind::First,
            false,
            NOW,
        )
        .unwrap();
    let i = portal.begin_enrol(&st, &link, &rng, NOW, ADDR).unwrap();
    let r = phone.register(&rp(), &b64::decode(&i.challenge_b64).unwrap(), Fmt::None);
    let signed = portal
        .finish_enrol(
            &mut st,
            &link,
            &RegistrationAnswer {
                challenge_id: &i.id,
                client_data_json: &r.client_data_json,
                attestation_object: &r.attestation_object,
            },
            "test phone",
            &rng,
            NOW,
            ADDR,
        )
        .unwrap();
    let cookie = signed.set_cookie().split(';').next().unwrap().to_string();
    let me = portal
        .authenticate(
            &st,
            &RequestCreds {
                cookie: Some(&cookie),
                authorization: None,
            },
            NOW,
        )
        .unwrap()
        .principal;
    Rig {
        cmds: TronCommands {
            core: Arc::new(core),
        },
        portal,
        st,
        rng,
        phone,
        me,
    }
}

impl Rig {
    fn stamp(&self) -> Stamp {
        Stamp::new(WhoPrincipal::Portal(self.me.clone()), None)
    }

    fn cred(&self) -> String {
        Portal::session_passkey_id(&self.st, &self.me).unwrap()
    }

    fn env(&self, ops: Value) -> CommandEnvelope {
        let body = json!({"v": 1, "mode": "plan", "ops": ops, "idempotency_key": "k-own-plan-1"});
        CommandEnvelope::parse(body.to_string().as_bytes()).unwrap()
    }

    /// The passkey check for `action`, as the browser and authenticator do.
    fn step_up(&mut self, action: &str) -> StepUp {
        self.step_up_at(action, NOW)
    }

    fn step_up_at(&mut self, action: &str, now: i64) -> StepUp {
        let i = self
            .portal
            .begin_step_up(&self.st, &self.me, action, &self.rng, now, ADDR)
            .unwrap();
        let x = self
            .phone
            .assert(&rp(), &b64::decode(&i.challenge_b64).unwrap());
        self.portal
            .finish_step_up(
                &mut self.st,
                &self.me,
                action,
                &AssertionAnswer {
                    challenge_id: &i.id,
                    credential_id: &x.credential_id,
                    authenticator_data: &x.authenticator_data,
                    client_data_json: &x.client_data_json,
                    signature: &x.signature,
                },
                now,
                ADDR,
            )
            .unwrap()
    }

    fn apply(&self, proof: &StepUp, plan_id: &str, key: &str) -> CommandReply {
        self.cmds
            .owner_apply_as("flynn", self.me.session_id(), proof, plan_id, key, NOW)
    }
}

/// An asset an agent imported and guessed at 0.5; its id.
fn guessed(t: &Rig, ext: &str) -> String {
    let tron = &t.cmds.core.tron;
    let agent = Principal::mcp("desk-a", "desk-a-s1");
    let ops = json!([{"op":"import_asset","source":"eero","external_id":ext,"fields":{"name":"Test phone"}}]);
    let p = tron.plan(&agent, &ops, None).unwrap();
    tron.apply(&agent, p.n, &format!("k-imp-{ext}")).unwrap();
    let id = tron.reader().read(|v, _| {
        v.items
            .values()
            .filter(|i| i.kind == "asset")
            .map(|i| flynnos_items::ids::display(i.id))
            .next_back()
            .unwrap()
    });
    // another agent assesses it: one never vouches for its own (AS-011)
    let other = Principal::mcp("desk-b", "desk-b-s1");
    let ops = json!([{"op":"assess","id":id,"confidence":0.5,"reason":"a guess"}]);
    let p = tron.plan(&other, &ops, None).unwrap();
    tron.apply(&other, p.n, &format!("k-as-{ext}")).unwrap();
    id
}

/// A confirm of `id` at the version it is at now.
fn confirm_op(t: &Rig, id: &str) -> Value {
    let n = flynnos_items::plan::parse_id(&**t.cmds.core.tron.reader().schema(), id).unwrap();
    let version = t.cmds.core.tron.reader().read(|v, _| v.items[&n].version);
    json!({"op":"confirm","id":id,"expected_version":format!("v:{version}")})
}

fn confirm_of(t: &Rig, id: &str) -> Value {
    let n = flynnos_items::plan::parse_id(&**t.cmds.core.tron.reader().schema(), id).unwrap();
    t.cmds
        .core
        .tron
        .reader()
        .read(|v, _| v.items[&n].fields["confirm"].clone())
}

#[test]
fn a_fresh_passkey_confirms_a_guessed_asset_as_flynn_on_the_web() {
    let mut t = rig();
    let id = guessed(&t, "cl-1");
    // as a person the confirm is refused (AS-002)
    let human = t.cmds.run_as(
        "flynn",
        &format!("portal:{}", t.me.session_id()),
        t.env(json!([confirm_op(&t, &id)])),
    );
    assert_eq!(
        human.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        human.body
    );

    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(json!([confirm_op(&t, &id)])))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    assert_eq!(
        confirm_of(&t, &id),
        json!("unconfirmed"),
        "a plan writes nothing"
    );
    assert_eq!(
        t.cmds
            .owner_action(&t.stamp(), &t.cred(), &plan_id)
            .as_deref(),
        Some(planned.action.as_str())
    );
    let proof = t.step_up(&planned.action);
    let r = t.apply(&proof, &plan_id, "k-own-apply-1");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(confirm_of(&t, &id), json!("confirmed"));
    let blob = t.cmds.core.tron.reader().read(|v, _| {
        v.journal
            .values()
            .rfind(|j| j.blob.str("key").as_deref() == Some("k-own-apply-1"))
            .unwrap()
            .blob
            .parse()
    });
    assert_eq!(blob["role"], "owner");
    assert_eq!(blob["channel"], "web");
    assert_eq!(blob["passkey"], t.cred());
    // the short id, never the authenticator's credential id
    assert_ne!(
        blob["passkey"],
        json!(Portal::session_credential(&t.st, &t.me).unwrap())
    );
    assert!(
        !blob
            .to_string()
            .contains(&Portal::session_credential(&t.st, &t.me).unwrap())
    );
}

#[test]
fn a_step_up_applies_when_the_sign_in_clock_is_ahead_of_the_wall_clock() {
    let mut t = rig();
    let id = guessed(&t, "cl-1");
    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(json!([confirm_op(&t, &id)])))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    // the wall clock (TRON's) jumped a day ahead and was put right, so the
    // sign-in clock keeps a day's lead
    let auth_now = NOW + flynnos_auth::portal_session::DAY_MS;
    let ttl = flynnos_auth::portal_session::STEP_UP_TTL_MS;
    let proof = t.step_up_at(&planned.action, auth_now);
    // too old on the sign-in clock: still refused
    let old = t.step_up_at(&planned.action, auth_now);
    let late = t.cmds.owner_apply(
        &t.stamp(),
        old,
        &plan_id,
        "k-own-apply-late",
        auth_now + ttl + 1,
    );
    assert_eq!(late.status, StatusCode::FORBIDDEN, "{}", late.body);
    let r = t.cmds.owner_apply(
        &t.stamp(),
        proof,
        &plan_id,
        "k-own-apply-1",
        auth_now + 1000,
    );
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(confirm_of(&t, &id), json!("confirmed"));
}

#[test]
fn a_step_up_for_one_plan_does_not_apply_another_and_is_not_kept() {
    let mut t = rig();
    let a = guessed(&t, "cl-1");
    let b = guessed(&t, "cl-2");
    let pa = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(json!([confirm_op(&t, &a)])))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let pb = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(json!([confirm_op(&t, &b)])))
        .unwrap_or_else(|r| panic!("{}", r.body));
    assert_ne!(pa.action, pb.action);
    let proof = t.step_up(&pa.action);
    let id_b = pb.reply.body["plan_id"].as_str().unwrap().to_string();
    let r = t.apply(&proof, &id_b, "k-own-apply-b");
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert_eq!(confirm_of(&t, &b), json!("unconfirmed"));
    // a late proof is refused too
    let id_a = pa.reply.body["plan_id"].as_str().unwrap().to_string();
    let late = t.cmds.owner_apply_as(
        "flynn",
        t.me.session_id(),
        &proof,
        &id_a,
        "k-own-apply-a",
        NOW + flynnos_auth::portal_session::STEP_UP_TTL_MS + 1,
    );
    assert_eq!(late.status, StatusCode::FORBIDDEN);
    assert_eq!(confirm_of(&t, &a), json!("unconfirmed"));
}

#[test]
fn a_step_up_plans_only_its_few_actions() {
    let t = rig();
    let r = t
        .cmds
        .owner_plan(
            &t.stamp(),
            &t.cred(),
            t.env(json!([{"op":"capture","subject":"not a step-up action"}])),
        )
        .err()
        .expect("refused");
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    assert!(r.body.to_string().contains("not_permitted"), "{}", r.body);
}

/// The labels of the category records, by code.
fn areas(t: &Rig) -> Vec<(String, String)> {
    t.cmds.core.tron.reader().read(|v, _| {
        v.items
            .values()
            .filter(|i| i.kind == "category")
            .map(|i| {
                let f = |k: &str| i.fields[k].as_str().unwrap().to_owned();
                (f("code"), f("label"))
            })
            .collect()
    })
}

fn new_area(label: &str) -> Value {
    json!([{"op":"add_category","code":"home","label":label}])
}

#[test]
fn a_fresh_passkey_adds_the_area_it_was_shown_and_no_other_label() {
    let mut t = rig();
    let session = format!("portal:{}", t.me.session_id());
    // a plain session cannot, planned or applied in one go
    let human = t.cmds.run_as("flynn", &session, t.env(new_area("Home")));
    assert_eq!(human.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        human.body.to_string().contains("not_permitted"),
        "{}",
        human.body
    );
    let body = json!({"v": 1, "mode": "apply", "ops": new_area("Home"), "idempotency_key": "k-plain-area"});
    let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
    assert_ne!(t.cmds.run_as("flynn", &session, env).status, StatusCode::OK);
    assert!(areas(&t).is_empty());

    let plan = |t: &Rig, label: &str| {
        let p = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(new_area(label)))
            .unwrap_or_else(|r| panic!("{}", r.body));
        let id = p.reply.body["plan_id"].as_str().unwrap().to_string();
        (p.action, id)
    };
    let (shown, shown_id) = plan(&t, "Home");
    let (other, other_id) = plan(&t, "Somewhere else");
    assert_ne!(shown, other, "the label is part of what is approved");
    let proof = t.step_up(&shown);
    // the answer for "Home" does not apply the plan with another label
    let r = t.apply(&proof, &other_id, "k-area-other");
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert!(areas(&t).is_empty());
    // nor does a plain session apply the owner's plan
    let body =
        json!({"v": 1, "mode": "apply", "plan_id": shown_id, "idempotency_key": "k-plain-plan"});
    let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
    assert_eq!(
        t.cmds.run_as("flynn", &session, env).status,
        StatusCode::NOT_FOUND
    );
    assert!(areas(&t).is_empty());
    let r = t.apply(&proof, &shown_id, "k-area-home");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(areas(&t), [("home".to_string(), "Home".to_string())]);
}

#[test]
fn a_step_up_refuses_any_other_shape_of_a_category_op() {
    let t = rig();
    for ops in [
        json!([{"op":"add_category","code":"home.solar","label":"Solar"}]),
        json!([{"op":"add_category","code":"home","label":"Home","parent":"x"}]),
        json!([{"op":"add_category","code":"home","label":"Home"},{"op":"add_category","code":"shed","label":"Shed"}]),
        json!([{"op":"archive_category","code":"home.solar"}]),
        json!([{"op":"unarchive_category","code":"home","id":"CAT-1"}]),
    ] {
        let r = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(ops.clone()))
            .err()
            .expect("refused");
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{ops}");
        assert!(r.body.to_string().contains("not_permitted"), "{}", r.body);
    }
}

/// The Portal compares these ids with what the person was shown before it
/// asks for the passkey (FT-686; `asOwner` in web/src/lib/auth.ts), so the
/// preview has one row with its id for every category the plan hides and
/// nothing else, after the one `bulk` row that sums them up.
#[test]
fn the_plan_to_hide_an_area_names_every_category_it_hides() {
    let mut t = rig();
    let p = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(new_area("Home")))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = p.reply.body["plan_id"].as_str().unwrap().to_string();
    let proof = t.step_up(&p.action);
    let r = t.apply(&proof, &plan_id, "k-area-home");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let mut want = vec![r.body["created"][0].as_str().unwrap().to_string()];

    let session = format!("portal:{}", t.me.session_id());
    let run = |ops: Value, key: &str| {
        let plan = t.cmds.run_as("flynn", &session, t.env(ops));
        assert_eq!(plan.status, StatusCode::OK, "{}", plan.body);
        let body = json!({"v": 1, "mode": "apply", "plan_id": plan.body["plan_id"], "idempotency_key": key});
        let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
        let r = t.cmds.run_as("flynn", &session, env);
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        r.body
    };
    for (code, label) in [("home.garden", "Garden"), ("home.roof", "Roof")] {
        let r = run(
            json!([{"op":"add_category","code":code,"label":label}]),
            &format!("k-add-{label}"),
        );
        want.push(r["created"][0].as_str().unwrap().to_string());
    }
    // one already hidden is not hidden again
    run(
        json!([{"op":"add_category","code":"home.attic","label":"Attic"}]),
        "k-add-attic",
    );
    run(
        json!([{"op":"archive_category","code":"home.attic"}]),
        "k-hide-attic",
    );

    let p = t
        .cmds
        .owner_plan(
            &t.stamp(),
            &t.cred(),
            t.env(json!([{"op":"archive_category","code":"home"}])),
        )
        .unwrap_or_else(|r| panic!("{}", r.body));
    want.sort();
    let rows = p.reply.body["preview"].as_array().unwrap();
    assert_eq!(rows[0]["op"], "bulk", "{rows:?}");
    let summed: Vec<&String> = rows[0]["targets"].as_object().unwrap().keys().collect();
    assert_eq!(summed, want.iter().collect::<Vec<_>>());
    let mut got: Vec<String> = rows[1..]
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_string())
        .collect();
    got.sort();
    assert_eq!(got, want);
}

// ---- accepting a waiting device (FT-747) ----

/// Run `ops` as an agent (a device writes itself in as waiting this way).
fn as_agent(t: &Rig, ops: Value, key: &str) {
    let tron = &t.cmds.core.tron;
    let agent = Principal::mcp("desk-a", "desk-a-s1");
    let p = tron.plan(&agent, &ops, None).unwrap();
    tron.apply(&agent, p.n, key).unwrap();
}

/// Run `ops` as the device tool's accept writes them, after Flynn's yes in a
/// chat (RC-042: no agent plan makes a device ready).
fn as_accept(t: &Rig, ops: Value, key: &str) {
    let tron = &t.cmds.core.tron;
    let who = Principal::mcp_accept("desk-a", "desk-a-s1");
    let p = tron.plan(&who, &ops, None).unwrap();
    tron.apply(&who, p.n, key).unwrap();
}

fn new_device(t: &Rig, name: &str, addr: &str, key: &str) {
    as_agent(
        t,
        json!([{"op":"create","kind":"device","fields":{"name":name,
            "addresses":[addr],"host_keys":["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEes/YKi+hfQyEN1HK0vQtAc8a8kroYoi40mxRvsWM1s"]}}]),
        key,
    );
}

fn state_of(t: &Rig, id: &str) -> (String, bool) {
    let n = flynnos_items::plan::parse_id(&**t.cmds.core.tron.reader().schema(), id).unwrap();
    t.cmds.core.tron.reader().read(|v, _| {
        let it = &v.items[&n];
        (
            it.fields["state"].as_str().unwrap_or("").to_owned(),
            it.voided,
        )
    })
}

fn version(t: &Rig, id: &str) -> String {
    let n = flynnos_items::plan::parse_id(&**t.cmds.core.tron.reader().schema(), id).unwrap();
    t.cmds
        .core
        .tron
        .reader()
        .read(|v, _| flynnos_items::engine::version_token(v.items[&n].version))
}

/// The accept as the page sends it: the ids and the versions it was shown.
fn accept(t: &Rig, id: &str, replaces: Option<&str>) -> Value {
    match replaces {
        None => json!([{"op":"accept_device","id":id,"expected_version":version(t, id)}]),
        Some(r) => json!([{"op":"accept_device","id":id,"expected_version":version(t, id),
            "replaces":r,"replaces_version":version(t, r)}]),
    }
}

#[test]
fn a_fresh_passkey_accepts_a_waiting_device_as_flynn_on_the_web() {
    let mut t = rig();
    new_device(&t, "bench", "192.0.2.10", "k-dev-new-1");
    assert_eq!(state_of(&t, "DV-1").0, "waiting");
    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(accept(&t, "DV-1", None)))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    assert_eq!(state_of(&t, "DV-1").0, "waiting", "a plan writes nothing");
    let proof = t.step_up(&planned.action);
    let r = t.apply(&proof, &plan_id, "k-dev-apply-1");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(state_of(&t, "DV-1").0, "ready");
    let blob = t.cmds.core.tron.reader().read(|v, _| {
        v.journal
            .values()
            .rfind(|j| j.blob.str("key").as_deref() == Some("k-dev-apply-1"))
            .unwrap()
            .blob
            .parse()
    });
    assert_eq!(blob["role"], "owner");
    assert_eq!(blob["channel"], "web");
    assert_eq!(blob["passkey"], t.cred());
    // the same proof applies nothing twice, and a late one nothing at all
    let again = t.apply(&proof, &plan_id, "k-dev-apply-2");
    assert_ne!(again.status, StatusCode::OK);
}

#[test]
fn only_a_waiting_device_is_accepted_and_nothing_else_about_a_device_changes() {
    let t = rig();
    new_device(&t, "bench", "192.0.2.10", "k-dev-new-1");
    new_device(&t, "tablet", "192.0.2.20", "k-dev-new-2");
    as_accept(
        &t,
        json!([{"op":"update","id":"DV-2","expected_version":"v:1","set":{"state":"ready"}}]),
        "k-dev-ready-2",
    );
    as_agent(
        &t,
        json!([{"op":"update","id":"DV-1","expected_version":"v:1","set":{"state":"retired"}}]),
        "k-dev-retire-1",
    );
    let refused = |ops: Value| {
        let r = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
            .err()
            .expect("refused");
        assert!(r.status.is_client_error(), "{}", r.body);
    };
    // ready and retired devices
    refused(accept(&t, "DV-2", None));
    refused(json!([{"op":"accept_device","id":"DV-1","expected_version":"v:2"}]));
    // raw ops: other fields, other states, a batch of two, a void alone
    new_device(&t, "shed", "192.0.2.30", "k-dev-new-3");
    for set in [
        json!({"state":"ready","notes":"x"}),
        json!({"state":"ready","addresses":["192.0.2.99"]}),
        json!({"state":"retired"}),
        json!({"notes":"x"}),
    ] {
        refused(json!([{"op":"update","id":"DV-3","expected_version":"v:1","set":set}]));
    }
    refused(json!([{"op":"void","id":"DV-3","expected_version":"v:1"}]));
    // an accept_device with anything extra, or beside another op
    refused(
        json!([{"op":"accept_device","id":"DV-3","expected_version":"v:1","set":{"notes":"x"}}]),
    );
    refused(
        json!([{"op":"accept_device","id":"DV-3","expected_version":"v:1"},{"op":"accept_device","id":"DV-3","expected_version":"v:1"}]),
    );
    // no version, or the id only
    refused(json!([{"op":"accept_device","id":"DV-3"}]));
    // a replaced device that is not ready
    refused(accept(&t, "DV-3", Some("DV-1")));
    assert_eq!(state_of(&t, "DV-3").0, "waiting");
}

#[test]
fn a_device_changed_after_the_plan_is_a_conflict_and_nothing_is_written() {
    let mut t = rig();
    new_device(&t, "bench", "192.0.2.10", "k-dev-new-1");
    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(accept(&t, "DV-1", None)))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    // the device rewrites itself before Flynn touches the key
    as_agent(
        &t,
        json!([{"op":"update","id":"DV-1","expected_version":"v:1","set":{"addresses":["192.0.2.66"]}}]),
        "k-dev-change-1",
    );
    let proof = t.step_up(&planned.action);
    let r = t.apply(&proof, &plan_id, "k-dev-apply-1");
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(state_of(&t, "DV-1").0, "waiting");
}

#[test]
fn the_same_device_set_up_again_is_one_approved_action_over_both_records() {
    let mut t = rig();
    new_device(&t, "bench", "192.0.2.10", "k-dev-new-1");
    as_accept(
        &t,
        json!([{"op":"update","id":"DV-1","expected_version":"v:1","set":{"state":"ready"}}]),
        "k-dev-ready-1",
    );
    new_device(&t, "bench", "192.0.2.11", "k-dev-new-2");
    // without replaces the same name is a conflict
    let r = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(accept(&t, "DV-2", None)))
        .err()
        .expect("refused");
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    // the names agree here, so only the set can be wrong: raw ops that hand over something else
    let (v1, v2) = (version(&t, "DV-1"), version(&t, "DV-2"));
    let r = t
        .cmds
        .owner_plan(
            &t.stamp(),
            &t.cred(),
            t.env(json!([
                {"op":"update","id":"DV-1","expected_version":v1,"set":{"state":"ready","addresses":["192.0.2.99"]}},
                {"op":"void","id":"DV-2","expected_version":v2,"reason":"x"}])),
        )
        .err()
        .expect("refused");
    assert!(r.body.to_string().contains("own identity"), "{}", r.body);
    let planned = t
        .cmds
        .owner_plan(
            &t.stamp(),
            &t.cred(),
            t.env(accept(&t, "DV-2", Some("DV-1"))),
        )
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    let proof = t.step_up(&planned.action);
    let r = t.apply(&proof, &plan_id, "k-dev-apply-1");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(state_of(&t, "DV-1"), ("ready".to_owned(), false));
    assert!(state_of(&t, "DV-2").1, "the new record is voided");
    let n = flynnos_items::plan::parse_id(&**t.cmds.core.tron.reader().schema(), "DV-1").unwrap();
    let addr = t
        .cmds
        .core
        .tron
        .reader()
        .read(|v, _| v.items[&n].fields["addresses"].clone());
    assert_eq!(addr, json!(["192.0.2.11"]));
}

#[test]
fn a_device_that_changed_since_it_was_shown_is_refused_before_any_plan() {
    let t = rig();
    new_device(&t, "bench", "192.0.2.10", "k-dev-new-1");
    as_accept(
        &t,
        json!([{"op":"update","id":"DV-1","expected_version":"v:1","set":{"state":"ready"}}]),
        "k-dev-ready-1",
    );
    new_device(&t, "bench", "192.0.2.11", "k-dev-new-2");
    let shown = accept(&t, "DV-2", Some("DV-1"));
    for (id, set) in [
        ("DV-2", json!({"addresses":["192.0.2.66"]})),
        ("DV-1", json!({"notes":"changed"})),
    ] {
        let v = version(&t, id);
        as_agent(
            &t,
            json!([{"op":"update","id":id,"expected_version":v,"set":set}]),
            &format!("k-dev-change-{id}"),
        );
        let r = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(shown.clone()))
            .err()
            .expect("refused");
        assert_eq!(r.status, StatusCode::CONFLICT, "{id}: {}", r.body);
    }
    assert_eq!(state_of(&t, "DV-2").0, "waiting");
    // a missing version is not guessed
    let r = t
        .cmds
        .owner_plan(
            &t.stamp(),
            &t.cred(),
            t.env(json!([{"op":"accept_device","id":"DV-2","replaces":"DV-1"}])),
        )
        .err()
        .expect("refused");
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
}

#[test]
fn an_id_is_matched_as_an_id_never_as_a_name_and_the_names_must_agree() {
    let t = rig();
    new_device(&t, "bench", "192.0.2.10", "k-dev-new-1");
    as_accept(
        &t,
        json!([{"op":"update","id":"DV-1","expected_version":"v:1","set":{"state":"ready"}}]),
        "k-dev-ready-1",
    );
    // a waiting device that is named like the ready one's id
    new_device(&t, "DV-1", "192.0.2.50", "k-dev-new-2");
    let r = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(accept(&t, "DV-1", None)))
        .err()
        .expect("DV-1 is the ready device, not the one named like it");
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
    // replacing DV-1 by the one named "DV-1": the names differ
    let r = t
        .cmds
        .owner_plan(
            &t.stamp(),
            &t.cred(),
            t.env(accept(&t, "DV-2", Some("DV-1"))),
        )
        .err()
        .expect("refused");
    assert!(r.status.is_client_error(), "{}", r.body);
    // a raw two-op replace whose set is not the new record's own identity
    let (v1, v2) = (version(&t, "DV-1"), version(&t, "DV-2"));
    let r = t
        .cmds
        .owner_plan(
            &t.stamp(),
            &t.cred(),
            t.env(json!([
                {"op":"update","id":"DV-1","expected_version":v1,"set":{"state":"ready","addresses":["192.0.2.99"]}},
                {"op":"void","id":"DV-2","expected_version":v2,"reason":"x"}])),
        )
        .err()
        .expect("refused");
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    assert!(r.body.to_string().contains("not_permitted"), "{}", r.body);
    // a plain accept of a device whose name another listed device has
    new_device(&t, "bench", "192.0.2.12", "k-dev-new-3");
    let raw = json!([{"op":"update","id":"DV-3","expected_version":version(&t, "DV-3"),"set":{"state":"ready"}}]);
    let r = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(raw))
        .err()
        .expect("same name, plain accept refused");
    assert!(r.body.to_string().contains("same name"), "{}", r.body);
}

#[test]
fn a_device_that_is_more_than_the_page_shows_cannot_be_approved() {
    let t = rig();
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEes/YKi+hfQyEN1HK0vQtAc8a8kroYoi40mxRvsWM1s";
    for (n, fields) in [
        json!({"name":"nokey","addresses":["192.0.2.20"],"host_keys":[key, "ssh-ed25519 AAAASyntheticOnly"]}),
        json!({"name":"hidden\u{202E}","addresses":["192.0.2.22"],"host_keys":[key]}),
    ]
    .into_iter()
    .enumerate()
    {
        as_agent(
            &t,
            json!([{"op":"create","kind":"device","fields":fields}]),
            &format!("k-dev-big-{n}"),
        );
        let id = format!("DV-{}", n + 1);
        let r = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(accept(&t, &id, None)))
            .err()
            .unwrap_or_else(|| panic!("{id} was approved"));
        assert!(r.body.to_string().contains("setup line"), "{id}: {}", r.body);
        assert_eq!(state_of(&t, &id).0, "waiting");
    }
}

#[test]
fn a_change_to_a_field_the_plan_does_not_write_is_still_refused_at_apply() {
    let mut t = rig();
    new_device(&t, "bench", "192.0.2.10", "k-dev-new-1");
    as_accept(
        &t,
        json!([{"op":"update","id":"DV-1","expected_version":"v:1","set":{"state":"ready"}}]),
        "k-dev-ready-1",
    );
    new_device(&t, "bench", "192.0.2.11", "k-dev-new-2");
    let planned = t
        .cmds
        .owner_plan(
            &t.stamp(),
            &t.cred(),
            t.env(accept(&t, "DV-2", Some("DV-1"))),
        )
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    // the older record gets new notes; the plan writes no notes
    let v = version(&t, "DV-1");
    as_agent(
        &t,
        json!([{"op":"update","id":"DV-1","expected_version":v,"set":{"notes":"changed"}}]),
        "k-dev-change-notes",
    );
    let proof = t.step_up(&planned.action);
    let r = t.apply(&proof, &plan_id, "k-dev-apply-2");
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(state_of(&t, "DV-2"), ("waiting".to_owned(), false));
}

// ---- answering a question (FT-1262) ----

/// An agent asks a question with two choices; its id.
fn asked_question(t: &Rig, key: &str) -> String {
    as_agent(
        t,
        json!([{"op":"create","kind":"task","fields":{"subject":"Synthetic task"}}]),
        &format!("{key}-t"),
    );
    let task = t
        .cmds
        .core
        .tron
        .reader()
        .read(|v, _| flynnos_items::ids::display(*v.items.keys().max().unwrap()));
    as_agent(
        t,
        json!([{"op":"ask","on":[task],"subject":"Approve it?","choices":["approve","not now"]}]),
        &format!("{key}-q"),
    );
    t.cmds
        .core
        .tron
        .reader()
        .read(|v, _| flynnos_items::ids::display(*v.items.keys().max().unwrap()))
}

fn answer_fields(t: &Rig, id: &str) -> (Value, Value) {
    let n = flynnos_items::plan::parse_id(&**t.cmds.core.tron.reader().schema(), id).unwrap();
    t.cmds.core.tron.reader().read(|v, _| {
        let f = &v.items[&n].fields;
        (
            f.get("answer").cloned().unwrap_or(Value::Null),
            f.get("status").cloned().unwrap_or(Value::Null),
        )
    })
}

fn answer_of(t: &Rig, id: &str, choice: &str) -> Value {
    json!([{"op":"answer","id":id,"expected_version":version(t, id),"answer":choice}])
}

#[test]
fn a_fresh_passkey_answers_a_question_as_flynn_on_the_web_and_a_plain_tap_cannot() {
    let mut t = rig();
    let id = asked_question(&t, "q1");
    // the plain command route stays a person: refused, nothing written
    let plain = t.cmds.run_as(
        "flynn",
        &format!("portal:{}", t.me.session_id()),
        t.env(answer_of(&t, &id, "approve")),
    );
    assert_eq!(
        plain.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        plain.body
    );
    assert_eq!(answer_fields(&t, &id).0, Value::Null);

    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(answer_of(&t, &id, "approve")))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    assert_eq!(
        answer_fields(&t, &id).0,
        Value::Null,
        "a plan writes nothing"
    );
    let proof = t.step_up(&planned.action);
    let r = t.apply(&proof, &plan_id, "k-own-apply-q1");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        answer_fields(&t, &id),
        (json!("approve"), json!("answered"))
    );
    let blob = t.cmds.core.tron.reader().read(|v, _| {
        v.journal
            .values()
            .rfind(|j| j.blob.str("key").as_deref() == Some("k-own-apply-q1"))
            .unwrap()
            .blob
            .parse()
    });
    assert_eq!(blob["role"], "owner");
    assert_eq!(blob["channel"], "web");
    assert_eq!(blob["passkey"], t.cred());
}

#[test]
fn a_passkey_for_one_answer_does_not_apply_another_answer_or_another_question() {
    let mut t = rig();
    let a = asked_question(&t, "qa");
    let b = asked_question(&t, "qb");
    let yes = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(answer_of(&t, &a, "approve")))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let no = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(answer_of(&t, &a, "not now")))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let other = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(answer_of(&t, &b, "approve")))
        .unwrap_or_else(|r| panic!("{}", r.body));
    assert_ne!(yes.action, no.action, "another choice");
    assert_ne!(yes.action, other.action, "another question");
    // the touch for "not now" cannot apply "approve" on the same question,
    // or "approve" on the other one
    let proof = t.step_up(&no.action);
    for (plan, key) in [(&yes, "k-own-apply-yes"), (&other, "k-own-apply-other")] {
        let plan_id = plan.reply.body["plan_id"].as_str().unwrap().to_string();
        let r = t.apply(&proof, &plan_id, key);
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    }
    assert_eq!(answer_fields(&t, &a).0, Value::Null);
    assert_eq!(answer_fields(&t, &b).0, Value::Null);
}

#[test]
fn a_step_up_answers_only_a_question_and_never_with_blank_words() {
    let t = rig();
    let id = asked_question(&t, "qc");
    // a blank answer
    let r = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(answer_of(&t, &id, "  ")));
    assert_eq!(
        r.err().expect("refused").status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    // a task is not a question
    let task = t.cmds.core.tron.reader().read(|v, _| {
        v.items
            .values()
            .find(|i| i.kind == "task")
            .map(|i| flynnos_items::ids::display(i.id))
            .unwrap()
    });
    let r = t.cmds.owner_plan(
        &t.stamp(),
        &t.cred(),
        t.env(answer_of(&t, &task, "approve")),
    );
    assert_eq!(
        r.err().expect("refused").status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(answer_fields(&t, &id).0, Value::Null);
}

#[test]
fn a_passkey_signs_the_owners_own_words_and_the_version_shown() {
    let mut t = rig();
    let id = asked_question(&t, "qw");
    let plan = |t: &Rig, words: &str| {
        t.cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(answer_of(t, &id, words)))
            .unwrap_or_else(|r| panic!("{}", r.body))
    };
    let said = plan(&t, "Wait until spring.");
    let swapped = plan(&t, "Do it now.");
    // the touch for one text cannot apply another
    let proof = t.step_up(&said.action);
    let plan_id = swapped.reply.body["plan_id"].as_str().unwrap().to_string();
    let r = t.apply(&proof, &plan_id, "k-own-words-swap");
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert_eq!(answer_fields(&t, &id).0, Value::Null);
    // a version that was not the one shown is not planned
    let stale = t.cmds.owner_plan(
        &t.stamp(),
        &t.cred(),
        t.env(json!([{"op":"answer","id":id,"expected_version":"v:999","answer":"Late."}])),
    );
    assert!(stale.is_err());
    let said = plan(&t, "Wait until spring.");
    let proof = t.step_up(&said.action);
    let plan_id = said.reply.body["plan_id"].as_str().unwrap().to_string();
    let r = t.apply(&proof, &plan_id, "k-own-words");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        answer_fields(&t, &id),
        (json!("Wait until spring."), json!("answered"))
    );
}

/// An article an agent wrote; its id.
fn written(t: &Rig, kind: &str, key: &str) -> String {
    let mut fields = json!({"title": "Synthetic standing note", "type": kind});
    if kind == "words" {
        fields["file"] = json!("synthetic-words.md");
        fields["label"] = json!("relayed");
    }
    as_agent(
        t,
        json!([{"op": "create", "kind": "article", "fields": fields}]),
        key,
    );
    t.cmds.core.tron.reader().read(|v, _| {
        let it = v.items.values().rfind(|i| i.kind == "article").unwrap();
        flynnos_items::ids::display(it.id)
    })
}

fn pin_of(id: &str, v: &str, pinned: bool) -> Value {
    json!([{"op": "update", "id": id, "expected_version": v, "set": {"pinned": pinned}}])
}

fn pinned(t: &Rig, id: &str) -> Value {
    let n = flynnos_items::plan::parse_id(&**t.cmds.core.tron.reader().schema(), id).unwrap();
    t.cmds
        .core
        .tron
        .reader()
        .read(|v, _| json!(v.items[&n].fields.get("pinned")))
}

/// Plan `ops` as the owner, pass the passkey check for it, apply.
fn owner_does(t: &mut Rig, ops: Value, key: &str) -> CommandReply {
    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    let proof = t.step_up(&planned.action);
    t.apply(&proof, &plan_id, key)
}

/// What an agent is told at `get @codex` and in its brief.
fn lists_pinned(t: &Rig, id: &str) -> (bool, bool) {
    let schema = t.cmds.core.tron.reader().schema().clone();
    t.cmds.core.tron.reader().read(|v, now| {
        let has = |x: &Value| {
            x.as_array()
                .is_some_and(|l| l.iter().any(|a| a["id"] == id))
        };
        let codex = schema.registry(v, now, "@codex").unwrap();
        let brief = schema.brief(v, now, 10, None);
        (
            has(&codex["pinned"]),
            brief.get("codex").is_some_and(|c| has(&c["pinned"])),
        )
    })
}

#[test]
fn a_fresh_passkey_pins_and_unpins_an_article_and_agents_are_shown_it() {
    let mut t = rig();
    let id = written(&t, "note", "k-art-1");
    let ops = pin_of(&id, &version(&t, &id), true);
    let r = owner_does(&mut t, ops, "k-own-pin-1");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(pinned(&t, &id), json!(true));
    assert_eq!(lists_pinned(&t, &id), (true, true));
    let ops = pin_of(&id, &version(&t, &id), false);
    let r = owner_does(&mut t, ops, "k-own-pin-2");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(pinned(&t, &id), json!(false));
    assert_eq!(lists_pinned(&t, &id), (false, false));
}

#[test]
fn nobody_but_the_stepped_up_owner_pins() {
    let t = rig();
    let id = written(&t, "note", "k-art-2");
    let v = version(&t, &id);
    // an agent
    let agent = Principal::mcp("desk-a", "desk-a-s1");
    assert!(
        t.cmds
            .core
            .tron
            .plan(&agent, &pin_of(&id, &v, true), None)
            .is_err()
    );
    // the signed-in Portal without a passkey check
    let plain = t.cmds.run_as(
        "flynn",
        &format!("portal:{}", t.me.session_id()),
        t.env(pin_of(&id, &v, true)),
    );
    assert_eq!(
        plain.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        plain.body
    );
    // a step-up carries a pin and nothing beside it
    let ops = json!([{"op": "update", "id": id, "expected_version": v,
                      "set": {"pinned": true, "body": "new text"}}]);
    assert!(
        t.cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
            .is_err()
    );
    assert_eq!(pinned(&t, &id), Value::Null);
}

#[test]
fn a_pin_of_a_text_that_changed_is_refused() {
    let mut t = rig();
    let id = written(&t, "note", "k-art-3");
    let shown = version(&t, &id);
    let edit = |v: &str, body: &str| json!([{"op": "update", "id": id, "expected_version": v, "set": {"body": body}}]);
    as_agent(&t, edit(&shown, "changed before the plan"), "k-art-3b");
    let r = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(pin_of(&id, &shown, true)))
        .err()
        .expect("a stale version does not plan");
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    // changed between the plan and the passkey check: nothing is written
    let now = version(&t, &id);
    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(pin_of(&id, &now, true)))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    let proof = t.step_up(&planned.action);
    as_agent(&t, edit(&now, "changed after the plan"), "k-art-3c");
    let r = t.apply(&proof, &plan_id, "k-own-pin-3");
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(pinned(&t, &id), Value::Null);
}

#[test]
fn a_part_added_to_a_words_article_after_the_plan_voids_the_approval() {
    let mut t = rig();
    let id = written(&t, "words", "k-art-4");
    let v = version(&t, &id);
    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(pin_of(&id, &v, true)))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    let proof = t.step_up(&planned.action);
    let hash = "a".repeat(64);
    let part = flynnos_items::store::BlobIn {
        hash: hash.clone(),
        size: 12,
        mime: "text/plain".into(),
    };
    let agent = Principal::mcp("desk-a", "desk-a-s1");
    t.cmds
        .core
        .tron
        .record_blobs(&agent, &[part], "k-art-4-up")
        .unwrap();
    as_agent(
        &t,
        json!([{"op": "attach", "id": id, "filename": "more.md",
                "blob": format!("blob:sha256:{hash}")}]),
        "k-art-4b",
    );
    assert_eq!(version(&t, &id), v, "the version alone would not show it");
    let r = t.apply(&proof, &plan_id, "k-own-pin-4");
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert_eq!(pinned(&t, &id), Value::Null);
}

/// An agent stores a synthetic blob; its reference.
fn stored_part(t: &Rig, hex: &str, key: &str) -> String {
    let part = flynnos_items::store::BlobIn {
        hash: hex.repeat(64),
        size: 12,
        mime: "text/plain".into(),
    };
    let agent = Principal::mcp("desk-a", "desk-a-s1");
    t.cmds.core.tron.record_blobs(&agent, &[part], key).unwrap();
    format!("blob:sha256:{}", hex.repeat(64))
}

fn attach_of(t: &Rig, id: &str, name: &str, hex: &str, key: &str) -> Value {
    let blob = stored_part(t, hex, &format!("{key}-up"));
    json!([{"op": "attach", "id": id, "filename": name, "blob": blob}])
}

/// A command from Flynn, signed in to the Portal.
fn flynn_runs(t: &Rig, mut body: Value) -> CommandReply {
    body["v"] = json!(1);
    body["idempotency_key"] = json!("k-flynn-part");
    let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
    let session = format!("portal:{}", t.me.session_id());
    t.cmds.run_as("flynn", &session, env)
}

/// The pinned rows of the brief and of `get @codex`, and the page's article,
/// all of which must agree: (last_changed_by, what changed since the pin).
fn since_pin(t: &Rig, id: &str) -> (Value, Value) {
    let schema = t.cmds.core.tron.reader().schema().clone();
    let n = flynnos_items::plan::parse_id(&*schema, id).unwrap();
    t.cmds.core.tron.reader().read(|v, now| {
        let row = |list: &Value| {
            let rows = list.as_array().expect("a list");
            rows.iter().find(|a| a["id"] == id).expect("pinned").clone()
        };
        let brief = row(&schema.brief(v, now, 10, None)["codex"]["pinned"]);
        let codex = row(&schema.registry(v, now, "@codex").unwrap()["pinned"]);
        for k in ["last_changed_by", "last_changed_at", "changed_since_pin"] {
            assert_eq!(brief[k], codex[k], "{k}");
        }
        let page = crate::portal_item::render_card(&*schema, v, n).unwrap();
        assert_eq!(
            page["article"]["changed_since_pin"],
            brief["changed_since_pin"]["by"]
        );
        (
            brief["last_changed_by"].clone(),
            brief["changed_since_pin"]["what"].clone(),
        )
    })
}

fn owner_pins(t: &mut Rig, id: &str, pin: bool, key: &str) {
    let ops = pin_of(id, &version(t, id), pin);
    let r = owner_does(t, ops, key);
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
}

#[test]
fn a_part_added_after_the_pin_is_named_until_flynn_pins_again() {
    let mut t = rig();
    let id = written(&t, "words", "k-since-1");
    let ops = attach_of(&t, &id, "first.md", "b", "k-since-1a");
    as_agent(&t, ops, "k-since-1b");
    owner_pins(&mut t, &id, true, "k-since-1c");
    assert_eq!(since_pin(&t, &id).1, Value::Null, "what he pinned");

    // Flynn's own part is not news to him
    let ops = attach_of(&t, &id, "his.md", "c", "k-since-1d");
    let r = flynn_runs(&t, json!({"mode": "plan", "ops": ops}));
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = flynn_runs(&t, json!({"mode": "apply", "plan_id": r.body["plan_id"]}));
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(since_pin(&t, &id), (json!("flynn"), Value::Null));

    let v = version(&t, &id);
    let ops = attach_of(&t, &id, "more.md", "d", "k-since-1f");
    as_agent(&t, ops, "k-since-1g");
    assert_eq!(version(&t, &id), v);
    assert_eq!(since_pin(&t, &id), (json!("desk-a"), json!("part added")));
    let ops = attach_of(&t, &id, "first.md", "e", "k-since-1h");
    as_agent(&t, ops, "k-since-1i");
    assert_eq!(
        since_pin(&t, &id),
        (json!("desk-a"), json!("part replaced"))
    );

    owner_pins(&mut t, &id, false, "k-since-1j");
    owner_pins(&mut t, &id, true, "k-since-1k");
    assert_eq!(since_pin(&t, &id), (json!("desk-a"), Value::Null));
}

#[test]
fn an_edit_after_the_pin_is_named_and_marks_are_not_edits() {
    let mut t = rig();
    let id = written(&t, "note", "k-since-2");
    owner_pins(&mut t, &id, true, "k-since-2a");
    let update = |t: &Rig, set: Value| json!([{"op": "update", "id": id, "expected_version": version(t, &id), "set": set}]);
    let ops = update(&t, json!({"favorite": true}));
    as_agent(&t, ops, "k-since-2b");
    assert_eq!(since_pin(&t, &id).1, Value::Null, "a star is not the text");
    let ops = update(&t, json!({"body": "Synthetic new text."}));
    as_agent(&t, ops, "k-since-2c");
    assert_eq!(since_pin(&t, &id), (json!("desk-a"), json!("edited")));
}

#[test]
fn a_part_added_after_the_passkey_was_checked_is_refused_by_the_apply_itself() {
    let mut t = rig();
    let id = written(&t, "words", "k-gap-1");
    let ops = pin_of(&id, &version(&t, &id), true);
    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    let proof = t.step_up(&planned.action);
    let me = Principal::web_owner(
        "flynn",
        format!("portal:{}", t.me.session_id()),
        proof.passkey_id(),
    );
    let n = plan_number(&plan_id).unwrap();
    let tron = &t.cmds.core.tron;
    assert_eq!(
        tron.step_up_action(&me, n).as_deref(),
        Some(proof.action()),
        "the check before the apply passes"
    );
    // the gap: the part lands between that check and the apply
    let ops = attach_of(&t, &id, "more.md", "f", "k-gap-1a");
    as_agent(&t, ops, "k-gap-1b");
    let r = done(
        tron.apply_step_up(&me, n, "k-gap-1c", proof.action()),
        &tron.reader(),
    );
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(pinned(&t, &id), Value::Null);
}

/// A rule an agent proposes; its id.
fn proposed_rule(t: &Rig, code: &str) -> String {
    let tron = &t.cmds.core.tron;
    let agent = Principal::mcp("desk-a", "desk-a-s1");
    let ops = json!([{"op":"create","kind":"rule","fields":{"code":code,"group":"S",
        "text":format!("Synthetic text of {code}."),"strength":"should","scope":"all",
        "decisions":["F-069.3"]}}]);
    let p = tron.plan(&agent, &ops, None).unwrap();
    tron.apply(&agent, p.n, &format!("k-rule-{code}")).unwrap();
    tron.reader().read(|v, _| {
        v.items
            .values()
            .filter(|i| i.kind == "rule")
            .map(|i| flynnos_items::ids::display(i.id))
            .next_back()
            .unwrap()
    })
}

fn rule_state(t: &Rig, id: &str) -> (String, bool, u32) {
    let n = flynnos_items::plan::parse_id(&**t.cmds.core.tron.reader().schema(), id).unwrap();
    t.cmds.core.tron.reader().read(|v, _| {
        let it = &v.items[&n];
        let state = it.fields.get("state").and_then(Value::as_str);
        (
            state.unwrap_or("proposed").to_string(),
            it.voided,
            it.version,
        )
    })
}

fn confirms(t: &Rig, ids: &[String]) -> Value {
    Value::Array(
        ids.iter()
            .map(|id| {
                let v = format!("v:{}", rule_state(t, id).2);
                json!({"op":"confirm","id":id,"expected_version":v})
            })
            .collect(),
    )
}

/// FT-483: three proposed rules on one passkey check; a person cannot confirm
/// them, and one that changed refuses all three.
#[test]
fn a_fresh_passkey_confirms_three_proposed_rules_at_the_versions_shown() {
    let mut t = rig();
    let ids: Vec<String> = ["RULE-Z-01", "RULE-Z-02", "RULE-Z-03"]
        .iter()
        .map(|c| proposed_rule(&t, c))
        .collect();
    let ops = confirms(&t, &ids);
    let human = t.cmds.run_as(
        "flynn",
        &format!("portal:{}", t.me.session_id()),
        t.env(ops.clone()),
    );
    assert_ne!(human.status, StatusCode::OK, "{}", human.body);

    let mut stale = ops.clone();
    stale[2]["expected_version"] = json!("v:9");
    let r = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(stale))
        .err()
        .expect("refused");
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);

    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    assert!(ids.iter().all(|id| rule_state(&t, id).0 == "proposed"));
    let proof = t.step_up(&planned.action);
    let r = t.apply(&proof, &plan_id, "k-own-rules-1");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    for id in &ids {
        assert_ne!(rule_state(&t, id).0, "proposed", "{id}");
    }
}

/// FT-483: Reject voids a proposal, and only a proposal.
#[test]
fn a_fresh_passkey_rejects_a_proposed_rule_and_not_a_confirmed_one() {
    let mut t = rig();
    let id = proposed_rule(&t, "RULE-Z-04");
    let reject = |t: &Rig| {
        let v = format!("v:{}", rule_state(t, &id).2);
        json!([{"op":"void","id":id,"expected_version":v}])
    };
    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(reject(&t)))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    let proof = t.step_up(&planned.action);
    let r = t.apply(&proof, &plan_id, "k-own-reject-1");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(rule_state(&t, &id).1, "voided");
    let again = t.cmds.owner_plan(&t.stamp(), &t.cred(), t.env(reject(&t)));
    assert!(again.is_err(), "nothing left to reject");
}

/// FT-483: the card holds what the confirm covers: when the rule goes live,
/// and the decisions with hidden characters written out, which blocks it.
#[test]
fn the_card_of_a_proposed_rule_shows_when_it_goes_live_and_what_is_hidden() {
    use crate::portal_item::StoreItem;
    use flynnos_portal_api::{ItemAnswer, ItemSource};
    let t = rig();
    let tron = &t.cmds.core.tron;
    let agent = Principal::mcp("desk-a", "desk-a-s1");
    let ops = json!([{"op":"create","kind":"rule","fields":{"code":"RULE-Z-05","group":"S",
        "text":"Synthetic text.","strength":"should","scope":"all",
        "goes_live":"on_switch","decisions":["F-069.3\u{e0041}"]}}]);
    let p = tron.plan(&agent, &ops, None).unwrap();
    tron.apply(&agent, p.n, "k-rule-card").unwrap();
    let id = tron.reader().read(|v, _| {
        let it = v.items.values().find(|i| i.kind == "rule").unwrap();
        flynnos_items::ids::display(it.id)
    });
    let ItemAnswer::Found(page) = StoreItem::new(tron.reader()).item(&id) else {
        panic!("{id} has no page");
    };
    let card = &page["proposal"];
    let fields = card["fields"].as_array().unwrap();
    for (name, value) in [
        ("goes_live", "on_switch"),
        ("decisions", "F-069.3<U+E0041>"),
    ] {
        assert!(
            fields.contains(&json!({"name": name, "value": value})),
            "{card}"
        );
    }
    assert!(card["blocked"].is_string(), "{card}");
}

/// FT-2012: in a list of confirms, an asset that changed since it was shown is
/// left out and named; the rest are confirmed by the one check.
#[test]
fn a_changed_asset_is_dropped_from_a_list_and_named() {
    let mut t = rig();
    let a = guessed(&t, "cl-a");
    let b = guessed(&t, "cl-b");
    let shown = |id: &str, v: &str| json!({"op":"confirm","id":id,"expected_version":v});
    let ops = json!([shown(&a, &version(&t, &a)), shown(&b, "v:1")]);
    let passkey = t.cred();
    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &passkey, t.env(ops))
        .unwrap_or_else(|r| panic!("{:?}", r.body));
    assert_eq!(planned.reply.body["dropped"], json!([b]));
    let proof = t.step_up(&planned.action);
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    let r = t.apply(&proof, &plan_id, "k-list-1");
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(confirm_of(&t, &a), json!("confirmed"));
    assert_eq!(confirm_of(&t, &b), json!("unconfirmed"));
}

/// Nothing left to confirm is a conflict, before any passkey prompt.
#[test]
fn a_list_of_only_changed_assets_is_refused_before_the_check() {
    let t = rig();
    let a = guessed(&t, "cl-a");
    let b = guessed(&t, "cl-b");
    let ops = json!([
        {"op":"confirm","id":a,"expected_version":"v:1"},
        {"op":"confirm","id":b,"expected_version":"v:1"}
    ]);
    let r = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
        .err()
        .expect("refused");
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.body["dropped"], json!([a, b]));
}

/// FT-2012: the Portal types a VIN alone; the ids an import kept stay, and
/// none of them comes back in the answer.
#[test]
fn a_vin_typed_on_the_portal_keeps_the_other_ids() {
    let t = rig();
    let ops = json!([{"op":"create","kind":"asset","fields":{"name":"Synthetic truck",
        "type":"vehicle","external_ids":{"ha_device":"SYNTH-HA-1"}}}]);
    as_agent(&t, ops, "k-truck-1");
    let body = json!({"v": 1, "mode": "apply", "idempotency_key": "k-vin-0001", "ops": [
        {"op":"update","id":"AS-1","expected_version": version(&t, "AS-1"),
         "set":{"external_ids":{"vin":"SYNTH-VIN-1"}}}]});
    let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
    let r = t.cmds.run_as("flynn", t.me.session_id(), env);
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert!(!r.body.to_string().contains("SYNTH-HA-1"), "{:?}", r.body);
    let ids = t.cmds.core.tron.reader().read(|v, _| {
        let it = v.items.values().find(|i| i.kind == "asset").unwrap();
        it.fields["external_ids"].clone()
    });
    assert_eq!(ids, json!({"ha_device":"SYNTH-HA-1","vin":"SYNTH-VIN-1"}));
}

/// FT-483 with FT-2012: an asset and a rule are each confirmed on a passkey
/// check, the record's kind picking the check; one list never holds both, not
/// even when leaving a changed asset out would leave rules alone.
#[test]
fn an_asset_and_a_rule_are_confirmed_each_and_never_in_one_list() {
    let mut t = rig();
    let asset = guessed(&t, "cl-a");
    let first = proposed_rule(&t, "RULE-Z-06");
    let second = proposed_rule(&t, "RULE-Z-07");
    let third = proposed_rule(&t, "RULE-Z-08");
    let rule = |t: &Rig, id: &str| confirms(t, &[id.to_owned()])[0].clone();
    let seen = json!({"op":"confirm","id":asset,"expected_version":version(&t, &asset)});
    let changed = json!({"op":"confirm","id":asset,"expected_version":"v:9"});

    for list in [
        json!([seen, rule(&t, &first)]),
        json!([changed, rule(&t, &first), rule(&t, &second)]),
        json!([{"op":"confirm","id":asset}]),
    ] {
        let r = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(list.clone()))
            .err()
            .expect("refused");
        assert!(!r.status.is_success(), "{list}: {}", r.body);
    }
    assert_eq!(confirm_of(&t, &asset), json!("unconfirmed"));

    for (n, ops) in [json!([seen]), json!([rule(&t, &third)])]
        .into_iter()
        .enumerate()
    {
        let planned = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
            .unwrap_or_else(|r| panic!("{}", r.body));
        let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
        let proof = t.step_up(&planned.action);
        let r = t.apply(&proof, &plan_id, &format!("k-own-each-{n}"));
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    assert_eq!(confirm_of(&t, &asset), json!("confirmed"));
    assert_eq!(rule_state(&t, &third).0, "live");
    assert_eq!(rule_state(&t, &first).0, "proposed");
}

/// Confirm proposed rules on one check, so they are live.
fn made_live(t: &mut Rig, ids: &[String], key: &str) {
    let ops = confirms(t, ids);
    let done = passkey_runs(t, ops, key);
    assert_eq!(done.status, StatusCode::OK, "{}", done.body);
}

/// One whole step-up: plan, passkey check, apply.
fn passkey_runs(t: &mut Rig, ops: Value, key: &str) -> CommandReply {
    let planned = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
    let proof = t.step_up(&planned.action);
    t.apply(&proof, &plan_id, key)
}

fn retire_of(t: &Rig, id: &str, by: &str) -> Value {
    json!({"op":"retire","id":id,"expected_version":format!("v:{}", rule_state(t, id).2),"by":by})
}

fn page_of(t: &Rig, id: &str) -> Value {
    use crate::portal_item::StoreItem;
    use flynnos_portal_api::{ItemAnswer, ItemSource};
    let ItemAnswer::Found(page) = StoreItem::new(t.cmds.core.tron.reader()).item(id) else {
        panic!("{id} has no page");
    };
    page
}

/// A live rule and the live rule whose text says it replaces it.
fn old_and_new(t: &mut Rig) -> (String, String) {
    let old = proposed_rule(t, "RULE-Y-01");
    made_live(t, std::slice::from_ref(&old), "k-own-old-1");
    let tron = &t.cmds.core.tron;
    let agent = Principal::mcp("desk-a", "desk-a-s1");
    let ops = json!([{"op":"create","kind":"rule","fields":{"code":"RULE-Y-02","group":"S",
        "text":format!("Synthetic newer text. Replaces {old}."),"strength":"safety","scope":"all",
        "decisions":["F-069.3"]}}]);
    let p = tron.plan(&agent, &ops, None).unwrap();
    tron.apply(&agent, p.n, "k-rule-new").unwrap();
    let new = tron.reader().read(|v, _| {
        let last = v.items.values().rfind(|i| i.kind == "rule");
        flynnos_items::ids::display(last.unwrap().id)
    });
    made_live(t, std::slice::from_ref(&new), "k-own-new-1");
    (old, new)
}

/// FT-483: the page offers the retire, pre-filled, and one check does it.
#[test]
fn a_fresh_passkey_retires_a_live_rule_and_the_confirm_did_not() {
    let mut t = rig();
    let (old, new) = old_and_new(&mut t);
    assert_eq!(rule_state(&t, &old).0, "live", "a confirm never retires");
    let page = page_of(&t, &old);
    assert_eq!(page["retire"]["by"], json!(new), "{page}");
    assert_eq!(page["retire"]["safety"], json!(false));
    let still = json!({"ids": [old], "in_effect": true});
    assert_eq!(page_of(&t, &new)["replaces_live"], still);
    assert_eq!(page_of(&t, &new)["retire"]["safety"], json!(true));

    let ops = json!([retire_of(&t, &old, &new)]);
    let done = passkey_runs(&mut t, ops, "k-own-retire-1");
    assert_eq!(done.status, StatusCode::OK, "{}", done.body);
    assert_eq!(rule_state(&t, &old).0, "retired");
    let page = page_of(&t, &old);
    assert!(page.get("retire").is_none(), "{page}");
    assert!(page_of(&t, &new).get("replaces_live").is_none());
}

/// A synthetic decision the agent writes; its id.
fn decision(t: &Rig, status: &str, key: &str) -> String {
    let mut fields = json!({"title":format!("Synthetic approval {key}"),"status":status});
    if status == "decided" {
        fields["decided_at"] = json!("2026-12-01");
        fields["source"] = json!("synthetic chat");
    }
    as_agent(
        t,
        json!([{"op":"create","kind":"decision","fields":fields}]),
        key,
    );
    t.cmds.core.tron.reader().read(|v, _| {
        let last = v.items.values().rfind(|i| i.kind == "decision");
        flynnos_items::ids::display(last.unwrap().id)
    })
}

/// Flynn, signed in on the Portal, sets a decision to decided himself.
fn flynn_decides(t: &Rig, id: &str) {
    let n = flynnos_items::plan::parse_id(&**t.cmds.core.tron.reader().schema(), id).unwrap();
    let version = t.cmds.core.tron.reader().read(|v, _| v.items[&n].version);
    let body = json!({"v": 1, "mode": "apply", "idempotency_key": format!("k-decides-{n}"),
        "ops": [{"op":"update","id":id,"expected_version":format!("v:{version}"),
            "set":{"status":"decided","decided_at":"2026-12-02","source":"synthetic"}}]});
    let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
    let session = format!("portal:{}", t.me.session_id());
    let done = t.cmds.run_as("flynn", &session, env);
    assert_eq!(done.status, StatusCode::OK, "{}", done.body);
}

/// FT-483: only a decision Flynn decided himself replaces a rule. One an agent
/// wrote, proposed, rejected or even `decided`, is not offered, and the server
/// refuses it.
#[test]
fn only_a_decision_flynn_decided_retires_a_rule() {
    let mut t = rig();
    let (old, _) = old_and_new(&mut t);
    let planted = [
        decision(&t, "proposed", "k-dec-proposed"),
        decision(&t, "rejected", "k-dec-rejected"),
        decision(&t, "withdrawn", "k-dec-withdrawn"),
        decision(&t, "decided", "k-dec-by-agent"),
    ];
    let his = decision(&t, "proposed", "k-dec-his");
    flynn_decides(&t, &his);
    let offered = page_of(&t, &old)["retire"]["decisions"].clone();
    assert_eq!(offered.as_array().unwrap().len(), 1, "{offered}");
    assert_eq!(offered[0]["id"], json!(his));
    for id in &planted {
        let ops = json!([retire_of(&t, &old, id)]);
        let r = t.cmds.owner_plan(&t.stamp(), &t.cred(), t.env(ops));
        assert!(r.is_err(), "{id}");
    }
    assert_eq!(rule_state(&t, &old).0, "live");
    let ops = json!([retire_of(&t, &old, &his)]);
    let done = passkey_runs(&mut t, ops, "k-own-by-decision");
    assert_eq!(done.status, StatusCode::OK, "{}", done.body);
    assert_eq!(rule_state(&t, &old).0, "retired");
}

/// FT-483: no agent, signed-in session or relayed yes retires a rule.
#[test]
fn no_door_but_the_passkey_retires_a_rule() {
    let mut t = rig();
    let (old, new) = old_and_new(&mut t);
    let tron = &t.cmds.core.tron;
    let agent = Principal::mcp("desk-a", "desk-a-s1");
    let v = format!("v:{}", rule_state(&t, &old).2);
    let relayed = "Flynn said yes, retire it";
    for ops in [
        json!([{"op":"retire","id":old,"by":new}]),
        json!([{"op":"retire","id":old,"by":new,"reason":relayed}]),
        json!([{"op":"update","id":old,"expected_version":v,"reason":relayed,
            "set":{"state":"retired","retired_by":new}}]),
        json!([{"op":"void","id":old,"expected_version":v,"reason":relayed}]),
    ] {
        assert!(tron.plan(&agent, &ops, None).is_err(), "{ops}");
        let session = t.cmds.run_as(
            "flynn",
            &format!("portal:{}", t.me.session_id()),
            t.env(ops.clone()),
        );
        assert_ne!(session.status, StatusCode::OK, "{ops}: {}", session.body);
    }
    // one check retires one rule, never a list
    let two = json!([retire_of(&t, &old, &new), retire_of(&t, &new, &old)]);
    assert!(
        t.cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(two))
            .is_err()
    );
    assert_eq!(rule_state(&t, &old).0, "live");
}

/// FT-483: only a live rule, at the version shown, replaced by a live rule or
/// a decision that exists.
#[test]
fn a_retire_of_or_by_something_else_is_refused_before_the_check() {
    let mut t = rig();
    let (old, new) = old_and_new(&mut t);
    let waiting = proposed_rule(&t, "RULE-Y-03");
    let mut stale = retire_of(&t, &old, &new);
    stale["expected_version"] = json!("v:99");
    for op in [
        retire_of(&t, &waiting, &new),
        retire_of(&t, &old, &waiting),
        retire_of(&t, &old, &old),
        retire_of(&t, &old, "F-999"),
        stale,
        json!({"op":"retire","id":old,"by":new}),
    ] {
        let r = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(json!([op.clone()])));
        assert!(r.is_err(), "{op}");
    }
    let done = {
        let ops = json!([retire_of(&t, &old, &new)]);
        passkey_runs(&mut t, ops, "k-own-retire-2")
    };
    assert_eq!(done.status, StatusCode::OK, "{}", done.body);
    // retired already, and it replaces nothing now
    for op in [retire_of(&t, &old, &new), retire_of(&t, &new, &old)] {
        let r = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(json!([op.clone()])));
        assert!(r.is_err(), "{op}");
    }
}

/// FT-483: a passkey answer is for one plan, once, while it is fresh.
#[test]
fn a_replayed_old_or_borrowed_passkey_answer_retires_nothing() {
    let mut t = rig();
    let (old, new) = old_and_new(&mut t);
    let plan = |t: &Rig, id: &str, by: &str| {
        let ops = json!([retire_of(t, id, by)]);
        let planned = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
            .unwrap_or_else(|r| panic!("{}", r.body));
        let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
        (plan_id, planned.action)
    };
    // an answer for one retire does not apply another
    let (other, _) = plan(&t, &new, &old);
    let (by_rule, action) = plan(&t, &old, &new);
    let proof = t.step_up(&action);
    let r = t.apply(&proof, &other, "k-own-borrow-1");
    assert_ne!(r.status, StatusCode::OK, "{}", r.body);
    // an old answer
    let old_proof = t.step_up_at(&action, NOW - 3_600_000);
    let r = t.apply(&old_proof, &by_rule, "k-own-old-proof");
    assert_ne!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(rule_state(&t, &old).0, "live");
    // the right one works once: the same answer retires nothing again
    let r = t.apply(&proof, &by_rule, "k-own-once-1");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = t.apply(&proof, &by_rule, "k-own-once-2");
    assert_ne!(r.status, StatusCode::OK, "{}", r.body);
}

/// FT-483: a change to the rule or to what replaces it, between the check and
/// the write, refuses the retire.
#[test]
fn a_record_changed_after_the_check_refuses_the_retire() {
    for (n, change_the_replacement) in [false, true].into_iter().enumerate() {
        let mut t = rig();
        let (old, new) = old_and_new(&mut t);
        let ops = json!([retire_of(&t, &old, &new)]);
        let planned = t
            .cmds
            .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
            .unwrap_or_else(|r| panic!("{}", r.body));
        let plan_id = planned.reply.body["plan_id"].as_str().unwrap().to_string();
        let proof = t.step_up(&planned.action);
        let changed = if change_the_replacement { &new } else { &old };
        // a field the confirm does not cover: the rule stays live
        let ops = json!([{"op":"update","id":changed,
            "expected_version":format!("v:{}", rule_state(&t, changed).2),
            "set":{"sources":"synthetic note"}}]);
        as_agent(&t, ops, "k-rule-touch");
        assert_eq!(rule_state(&t, changed).0, "live");
        let r = t.apply(&proof, &plan_id, &format!("k-own-changed-{n}"));
        assert_ne!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(rule_state(&t, &old).0, "live");
    }
}
