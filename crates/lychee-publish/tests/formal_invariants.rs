use std::fs;
use std::future::pending;
use std::io::Cursor;
use std::sync::Mutex;

use lychee_publish::platforms::blackbox::Blackbox;
use lychee_publish::platforms::cos::{CosSigningInput, sign_v5};
use lychee_publish::platforms::curseforge::CurseForge;
use lychee_publish::session::{SessionCipher, SessionStore, StoredSession};
use lychee_publish::{
    Action, Artifact, Deletion, Operation, Outcome, PlanMode, PlatformId, PublishEngine,
    PublishError, PublishPlatform, PublishRequest, Readback, Receipt, Resource, Run, State,
    Submission, Target,
};
use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use serde_json::json;
use zip::{ZipWriter, write::SimpleFileOptions};

fn signing_input(secret: &str) -> CosSigningInput {
    CosSigningInput {
        method: "PUT".into(),
        path: "/archive.zip".into(),
        headers: vec![],
        query: vec![],
        secret_id: "fixture-id".into(),
        secret_key: secret.into(),
        start: 1,
        end: 2,
    }
}

const PERMUTATIONS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

// The store owns slot selection and stale-write detection. Bind fixture bytes to the
// supplied entropy so a read with the wrong slot identity also fails on non-Windows hosts.
struct FixtureCipher;

impl SessionCipher for FixtureCipher {
    fn encrypt(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, PublishError> {
        Ok([entropy, &[0], plaintext].concat())
    }
    fn decrypt(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, PublishError> {
        ciphertext
            .strip_prefix(entropy)
            .and_then(|bytes| bytes.strip_prefix(&[0]))
            .map(<[u8]>::to_vec)
            .ok_or_else(|| PublishError::Protocol("wrong slot".into()))
    }
}

fn session(
    platform: PlatformId,
    account: &str,
    credential: &str,
    use_ntes_sess: bool,
) -> StoredSession {
    match platform {
        PlatformId::Dd => StoredSession::Dd {
            uid: account.into(),
            ntes_yd_sess: credential.into(),
            cookie_name: if use_ntes_sess {
                lychee_publish::session::DdSessionCookieName::NtesSess
            } else {
                lychee_publish::session::DdSessionCookieName::NtesYdSess
            },
            token: None,
            token_updated_at: None,
            dd_root: None,
        },
        PlatformId::Blackbox => StoredSession::Blackbox {
            heybox_id: account.into(),
            pkey: credential.into(),
            device_id: "test".into(),
            web_version: "1".into(),
            expire_at: None,
            cookies: vec![],
        },
        PlatformId::Modus => StoredSession::Modus {
            user_id: account.into(),
            token: credential.into(),
            device_id: None,
            expire_at: None,
            author_name: None,
        },
        _ => unreachable!("only session-enabled platforms are generated"),
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        rng_seed: RngSeed::Fixed(0x1c4e_0002),
        failure_persistence: None,
        ..ProptestConfig::with_cases(64)
    })]

    #[test]
    fn blackbox_icon_plans_require_heybox_hosted_urls(
        host in "[a-z][a-z0-9-]{0,20}", folder in "[a-zA-Z0-9_-]{1,24}", file in "[a-z0-9_-]{1,32}"
    ) {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        let platform = Blackbox::from_session_provider("42", "http://127.0.0.1:9", || panic!("offline plan requested credentials")).unwrap();
        let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        for (origin, valid) in [(format!("{host}.example"), false), ("wow.max-c.com".to_owned(), true)] {
            let url = format!("https://{origin}/wow/img/{folder}/{file}.png");
            for (action, resource, metadata) in [
                (Action::Create, Resource::Plugin, json!({"mode":"ORIGINAL","pluginName":"Plugin","pluginSummary":"Addon","type":1,
                    "versionName":"1","categoryIds":[1],"gameVersionIds":[23],"packageUrl":"https://cdn.example/package.zip","iconUrl":url})),
                (Action::Update, Resource::Project, json!({"name":"Same", "logoUrl":url})),
            ] {
                let mut req = request(action);
                req.platform = PlatformId::Blackbox;
                req.target = Target { project:"73".into(), resource, id:(action == Action::Update).then(|| "73".into()) };
                req.metadata = metadata;
                let result = runtime.block_on(engine.run(PlanMode::Plan, &req));
                if valid {
                    prop_assert!(matches!(result, Ok(Run::Plan(_))));
                } else {
                    prop_assert!(matches!(result, Err(PublishError::Input(_))));
                }
                prop_assert!(!journal.exists());
            }
        }
    }

    #[test]
    fn cos_signatures_are_invariant_under_header_and_query_permutations(
        value in "[a-zA-Z0-9 +/~%]{1,16}", query in any::<String>(), start in 0..=u32::MAX,
        duration in 1..=u32::MAX,
    ) {
        let mut input = signing_input("fixture-secret");
        input.start = u64::from(start);
        input.end = input.start + u64::from(duration);
        let headers = [
            ("Host".into(), "example.test".into()), ("X-Meta".into(), value.clone()),
            ("x-meta".into(), format!("second-{value}")),
        ];
        let queries = [
            ("name".into(), query.clone()), ("list".into(), value), ("NAME".into(), format!("!{query}")),
        ];
        input.headers = headers.to_vec();
        input.query = queries.to_vec();
        let signed = sign_v5(&input).unwrap();
        let lifetime = format!("{};{}", input.start, input.end);
        for field in [format!("q-sign-time={lifetime}"), format!("q-key-time={lifetime}")] {
            prop_assert!(signed.split('&').any(|pair| pair == field));
        }
        for h in PERMUTATIONS {
            input.headers = h.map(|i| headers[i].clone()).to_vec();
            for q in PERMUTATIONS {
                input.query = q.map(|i| queries[i].clone()).to_vec();
                prop_assert_eq!(sign_v5(&input).unwrap(), &*signed);
            }
        }
        input.headers[0].1.push('x');
        prop_assert_ne!(sign_v5(&input).unwrap(), &*signed);
        input.headers = headers.to_vec();
        input.query[0].1.push('x');
        prop_assert_ne!(sign_v5(&input).unwrap(), signed);
    }

    #[test]
    fn invalid_signing_windows_and_fields_do_not_disclose_secrets(
        id in any::<u64>(), start in any::<u64>(), end in any::<u64>(),
    ) {
        let secret = format!("fixture-private-{id}");
        let token = format!("fixture-token-{id}");
        let base = CosSigningInput {
            headers: vec![("x-cos-security-token".into(), token.clone())],
            ..signing_input(&secret)
        };
        for invalid in [
            CosSigningInput { start, end: start, ..base.clone() },
            CosSigningInput { start: start.max(end), end: start.min(end), ..base.clone() },
            CosSigningInput { headers: vec![("invalid header".into(), token.clone())], ..base.clone() },
            CosSigningInput { path: format!("/{secret}\n"), ..base.clone() },
            CosSigningInput { secret_id: format!("{token}!"), ..base.clone() },
            CosSigningInput { query: vec![(String::new(), secret.clone())], ..base.clone() },
        ] {
            let error = sign_v5(&invalid).unwrap_err();
            prop_assert!(matches!(error, PublishError::Input(_)));
            let diagnostic = format!("{error} {error:?} {}", serde_json::to_string(&error).unwrap());
            prop_assert!(!diagnostic.contains(&secret));
            prop_assert!(!diagnostic.contains(&token));
        }
    }

    #[test]
    fn session_renewal_is_bound_to_the_current_account_platform_and_login(
        suffix in "[a-z0-9]{1,10}", index in 0..3usize, step in 1..=2usize, nonce in any::<u64>(),
        logout in any::<bool>(), use_ntes_sess in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::with_cipher(dir.path(), FixtureCipher);
        let platforms = [PlatformId::Dd, PlatformId::Blackbox, PlatformId::Modus];
        let primary = platforms[index];
        let neighbor = platforms[(index + step) % platforms.len()];
        let account = format!("A{suffix}");
        let other_account = format!("a{suffix}");
        let login = session(primary, &account, &format!("issued-{nonce}"), use_ntes_sess);
        let updated = session(primary, &account, &format!("renewed-{nonce}"), use_ntes_sess);
        let replaced = session(primary, &account, &format!("new-login-{nonce}"), use_ntes_sess);
        let other = session(primary, &other_account, "other-account", use_ntes_sess);
        let other_platform = session(neighbor, &account, "other-platform", use_ntes_sess);

        store.save(&account, &login).unwrap();
        prop_assert_eq!(store.load(primary, &other_account).unwrap(), None);
        prop_assert_eq!(store.load(neighbor, &account).unwrap(), None);
        store.save(&other_account, &other).unwrap();
        store.save(&account, &other_platform).unwrap();
        for result in [
            store.renew(&other_account, &login, &updated),
            store.renew(&account, &login, &other),
            store.renew(&account, &login, &other_platform),
        ] {
            prop_assert!(matches!(result, Err(PublishError::Protocol(_))));
        }
        prop_assert_eq!(store.load(primary, &account).unwrap(), Some(login.clone()));
        let expected = if logout {
            store.delete(primary, &account).unwrap();
            None
        } else {
            store.save(&account, &replaced).unwrap();
            Some(replaced)
        };
        prop_assert!(matches!(store.renew(&account, &login, &updated), Err(PublishError::Capability(_))));
        prop_assert_eq!(store.load(primary, &account).unwrap(), expected);
        prop_assert_eq!(store.load(primary, &other_account).unwrap(), Some(other));
        // The current login in a neighboring slot can still renew.
        let valid_renewal = session(neighbor, &account, "renewed-neighbor", use_ntes_sess);
        store.renew(&account, &other_platform, &valid_renewal).unwrap();
        prop_assert_eq!(store.load(neighbor, &account).unwrap(), Some(valid_renewal));
    }

    #[test]
    fn archive_member_names_cannot_escape_the_archive_root(
        folder in "[a-z]{1,12}", file in "[a-z]{1,12}\\.lua", drive in b'A'..=b'Z',
    ) {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("fixture.zip");
        let local_state = dir.path().join("publish");
        let no_auth = || panic!("planning requested a credential");
        let endpoint = "http://127.0.0.1:1";
        let adapter = CurseForge::with_endpoints("test", endpoint, endpoint, no_auth, no_auth).unwrap();
        let engine = PublishEngine::new(&adapter, &local_state.join("journal"), &[]).unwrap();
        let req = PublishRequest {
            platform: PlatformId::Curseforge,
            target: Target { project: "12".into(), resource: Resource::Plugin, id: None },
            artifact: Some(archive_path.clone()),
            metadata: json!({"releaseType":"release", "changelog":"test", "gameVersions":[1]}),
            ..request(Action::Upload)
        };
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let plan = |name: &str| {
            // Each ZIP contains just one empty entry and is only opened for validation.
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            fs::write(&archive_path, zip.finish().unwrap().into_inner()).unwrap();
            rt.block_on(engine.run(PlanMode::Plan, &req))
        };
        let safe = format!("{folder}/{file}");
        prop_assert!(matches!(plan(&safe), Ok(Run::Plan(_))));
        let drive = char::from(drive);
        for name in [
            format!("../{file}"), format!("{folder}/../{file}"), format!("/{folder}/{file}"),
            format!("{drive}:/{folder}/{file}"), format!("{drive}:{file}"),
            format!(r"{drive}:\{folder}\{file}"), format!(r"\\{folder}\{file}"),
        ] {
            let result = plan(&name);
            prop_assert!(matches!(&result, Err(PublishError::Input(reason)) if reason.contains("unsafe ZIP member path")),
                "unexpected validation result for {}: {:?}", name, result);
        }
        prop_assert!(!local_state.try_exists().unwrap());
    }
    #[test]
    fn dd_backup_pack_is_deterministic_outside_game_root_and_passes_upload_plan(
        addon in "[A-Za-z][A-Za-z0-9_]{1,12}",
        material in "[A-Za-z][A-Za-z0-9_]{1,12}",
        font in "[A-Za-z][A-Za-z0-9_]{1,10}",
        role in "[A-Za-z][A-Za-z0-9_]{1,10}",
        label_len in 1..=14usize,
        game_idx in 0..6usize,
    ) {
        use lychee_publish::platforms::dd::backup::{DdBackupPackSpec, game_type_for_product, pack_dd_backup};
        use lychee_publish::platforms::dd::{Dd, DdSigner, SignedRequest};
        use lychee_core::ProductCatalog;

        prop_assume!(!material.eq_ignore_ascii_case("AddOns"));
        let product = ProductCatalog::ALL.products[game_idx];
        let game_type = game_type_for_product(product.id);
        let dir = tempfile::tempdir().unwrap();
        let wow_root = dir.path().join("World of Warcraft");
        let flavor_root = wow_root.join(product.folder);
        let addon_dir = flavor_root.join("Interface").join("AddOns").join(&addon);
        let mat_dir = flavor_root.join("Interface").join(&material);
        let fonts_dir = flavor_root.join("Fonts");
        let role_dir = flavor_root.join("WTF").join("Account").join("ACC#1").join("Realm").join(&role);
        fs::create_dir_all(&addon_dir).unwrap();
        fs::create_dir_all(&mat_dir).unwrap();
        fs::create_dir_all(&fonts_dir).unwrap();
        fs::create_dir_all(&role_dir).unwrap();
        fs::write(addon_dir.join(format!("{addon}.toc")), b"## Title: Test\n").unwrap();
        fs::write(mat_dir.join("tex.tga"), b"mat").unwrap();
        fs::write(fonts_dir.join(format!("{font}.ttf")), b"ttf").unwrap();
        fs::write(role_dir.join("layout.txt"), b"wtf").unwrap();

        let label: String = "荔".repeat(label_len);
        let out_inside_flavor = flavor_root.join("backup.zip");
        let out_inside_parent = wow_root.join("backup.zip");
        for forbidden in [out_inside_flavor, out_inside_parent] {
            let bad = DdBackupPackSpec {
                root: flavor_root.clone(),
                game_type,
                name: Some(label.clone()),
                output: forbidden.clone(),
                all: true,
                ..Default::default()
            };
            prop_assert!(matches!(pack_dd_backup(&bad, &[]), Err(PublishError::Input(_))));
            prop_assert!(!forbidden.exists());
        }

        let too_long = DdBackupPackSpec {
            root: flavor_root.clone(),
            game_type,
            name: Some("荔".repeat(15)),
            output: dir.path().join("out/too-long.zip"),
            all: true,
            ..Default::default()
        };
        prop_assert!(matches!(pack_dd_backup(&too_long, &[]), Err(PublishError::Input(_))));
        prop_assert!(!too_long.output.exists());

        let out_a = dir.path().join("out/a.zip");
        let out_b = dir.path().join("out/b.zip");
        let spec_a = DdBackupPackSpec {
            root: flavor_root.clone(),
            game_type,
            name: Some(label.clone()),
            output: out_a.clone(),
            all: true,
            ..Default::default()
        };
        let spec_b = DdBackupPackSpec {
            output: out_b.clone(),
            ..spec_a
        };
        let spec_a = DdBackupPackSpec {
            root: flavor_root,
            game_type,
            name: Some(label),
            output: out_a.clone(),
            all: true,
            ..Default::default()
        };
        let rep_a = pack_dd_backup(&spec_a, &[]).unwrap();
        let rep_b = pack_dd_backup(&spec_b, &[]).unwrap();
        prop_assert_eq!(&rep_a.archive_blake3, &rep_b.archive_blake3);
        prop_assert_eq!(fs::read(&out_a).unwrap(), fs::read(&out_b).unwrap());

        struct NoopSigner;
        impl DdSigner for NoopSigner {
            fn sign(&self, _: &url::Url, _: Option<&[u8]>) -> Result<SignedRequest, PublishError> {
                panic!("plan must not sign")
            }
        }
        let dd = Dd::with_endpoint("fixture", "http://127.0.0.1:1", NoopSigner).unwrap();
        let journal = dir.path().join("journal");
        let engine = PublishEngine::new(&dd, &journal, &[]).unwrap();
        let req = PublishRequest {
            op_id: "dd-pack-plan".into(),
            platform: PlatformId::Dd,
            action: Action::Upload,
            target: Target {
                project: game_type.to_string(),
                resource: Resource::Backup,
                id: None,
            },
            artifact: Some(out_a),
            backup_output: None,
            metadata: json!({}),
        };
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        prop_assert!(matches!(rt.block_on(engine.run(PlanMode::Plan, &req)), Ok(Run::Plan(_))));
        prop_assert!(!journal.exists());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstSubmit {
    RejectBeforeClaim,
    RejectAfterClaim,
    PauseAfterClaim,
    LoseReply,
    Verify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Preflight,
    Submit,
    Readback,
    CheckDelete,
    Delete,
    ReadbackDelete,
}

struct OfflinePlatform {
    first: FirstSubmit,
    calls: Mutex<Vec<Call>>,
}

impl OfflinePlatform {
    fn new(first: FirstSubmit) -> Self {
        Self {
            first,
            calls: Mutex::default(),
        }
    }
    fn record(&self, call: Call) {
        self.calls.lock().unwrap().push(call);
    }
    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
}

impl PublishPlatform for OfflinePlatform {
    fn id(&self) -> PlatformId {
        PlatformId::Modus
    }
    fn binding(&self) -> &str {
        "offline"
    }
    fn validate(
        &self,
        _: &PublishRequest,
        _: Option<&Artifact>,
    ) -> Result<Vec<String>, PublishError> {
        Ok(vec![])
    }
    fn preflight(&self, _: &PublishRequest) -> Result<(), PublishError> {
        self.record(Call::Preflight);
        Ok(())
    }
    async fn submit(
        &self,
        submission: &Submission<'_>,
        _: &PublishRequest,
        _: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        self.record(Call::Submit);
        if self.first == FirstSubmit::RejectBeforeClaim {
            return Err(PublishError::Rejected("before claim".into()));
        }
        submission.claim()?;
        match self.first {
            FirstSubmit::RejectAfterClaim => Err(PublishError::Rejected("after claim".into())),
            FirstSubmit::PauseAfterClaim => pending().await,
            FirstSubmit::LoseReply => Err(PublishError::Pending("reply lost".into())),
            FirstSubmit::Verify => Ok(Receipt {
                remote_id: "original".into(),
            }),
            FirstSubmit::RejectBeforeClaim => unreachable!(),
        }
    }
    async fn readback(
        &self,
        _: &Operation,
        receipt: Option<&Receipt>,
    ) -> Result<Readback, PublishError> {
        self.record(Call::Readback);
        Ok(receipt
            .cloned()
            .map_or(Readback::Pending, Readback::Verified))
    }
    async fn check_delete(&self, _: &Operation, _: &Receipt) -> Result<(), PublishError> {
        self.record(Call::CheckDelete);
        Ok(())
    }
    async fn delete(&self, _: &Deletion<'_>) -> Result<(), PublishError> {
        self.record(Call::Delete);
        Ok(())
    }
    async fn readback_delete(&self, _: &Operation, _: &Receipt) -> Result<Readback, PublishError> {
        self.record(Call::ReadbackDelete);
        Ok(Readback::Deleted)
    }
}

fn request(action: Action) -> PublishRequest {
    PublishRequest {
        op_id: "original-ticket".into(),
        platform: PlatformId::Modus,
        action,
        target: Target {
            project: "test".into(),
            resource: Resource::Project,
            id: (action == Action::Update).then(|| "original".into()),
        },
        artifact: None,
        backup_output: None,
        metadata: json!({}),
    }
}

async fn execute(engine: &PublishEngine<'_, OfflinePlatform>, request: &PublishRequest) -> Outcome {
    match engine.run(PlanMode::Execute, request).await.unwrap() {
        Run::Execute(outcome) => outcome,
        Run::Plan(_) => panic!("execute returned a plan"),
    }
}

#[tokio::test]
async fn planning_leaves_the_filesystem_and_remote_platform_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let platform = OfflinePlatform::new(FirstSubmit::Verify);
    let engine = PublishEngine::new(&platform, &dir.path().join("publish/journal"), &[]).unwrap();
    for action in [Action::Create, Action::Update, Action::Upload] {
        let req = request(action);
        let Run::Plan(plan) = engine.run(PlanMode::Plan, &req).await.unwrap() else {
            panic!("plan executed a mutation");
        };
        assert_eq!(plan.operation.state, State::Planned);
        assert_eq!(plan.operation.op_id, req.op_id);
        let mut invalid = req;
        invalid.op_id.clear();
        assert!(matches!(
            engine.run(PlanMode::Plan, &invalid).await,
            Err(PublishError::Selection(_))
        ));
        assert!(platform.calls().is_empty());
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
    }
}

#[tokio::test]
async fn journal_recovery_preserves_terminal_states_and_never_calls_submit_again() {
    use FirstSubmit::*;
    for first in [
        RejectBeforeClaim,
        RejectAfterClaim,
        PauseAfterClaim,
        LoseReply,
        Verify,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let platform = OfflinePlatform::new(first);
        let root = dir.path().join("journal");
        let reopen = || PublishEngine::new(&platform, &root, &[]).unwrap();
        let req = request(Action::Create);
        let id = &req.op_id;
        let engine = reopen();
        let expected = match first {
            PauseAfterClaim => {
                // Poll the submitter up to its durable claim, observe it while the lease is
                // held, then drop its future to model an interrupted submitter.
                tokio::select! {
                    biased;
                    result = engine.run(PlanMode::Execute, &req) => panic!("unexpected completion {result:?}"),
                    () = async {
                        assert_eq!(reopen().status(id).await.unwrap().operation.state, State::Submitted);
                        assert_eq!(execute(&reopen(), &req).await.operation.state, State::Submitted);
                    } => {}
                }
                State::Unknown
            }
            RejectBeforeClaim | RejectAfterClaim => {
                assert_eq!(
                    execute(&engine, &req).await.operation.state,
                    State::Rejected
                );
                State::Rejected
            }
            LoseReply => {
                assert_eq!(execute(&engine, &req).await.operation.state, State::Unknown);
                State::Unknown
            }
            Verify => {
                assert_eq!(
                    execute(&engine, &req).await.operation.state,
                    State::Verified
                );
                assert_eq!(
                    engine.delete(id).await.unwrap().operation.state,
                    State::Deleted
                );
                State::Deleted
            }
        };
        let prior = platform.calls();
        for _ in 0..2 {
            let engine = reopen();
            assert_eq!(
                execute(&engine, &req).await.operation.state,
                expected,
                "{first:?}"
            );
            assert_eq!(engine.resume(id).await.unwrap().operation.state, expected);
            assert_eq!(engine.status(id).await.unwrap().operation.state, expected);
            match expected {
                State::Deleted => {
                    assert_eq!(engine.delete(id).await.unwrap().operation.state, expected)
                }
                State::Rejected => assert!(matches!(
                    engine.delete(id).await,
                    Err(PublishError::Rejected(_))
                )),
                State::Unknown => assert!(matches!(
                    engine.delete(id).await,
                    Err(PublishError::Pending(_))
                )),
                _ => unreachable!(),
            }
            let changed = PublishRequest {
                metadata: json!({"changed": true}),
                ..req.clone()
            };
            assert!(matches!(
                engine.run(PlanMode::Execute, &changed).await,
                Err(PublishError::Selection(_))
            ));
        }
        let calls = platform.calls();
        assert_eq!(
            calls.iter().filter(|&&call| call == Call::Submit).count(),
            1,
            "{first:?}"
        );
        assert_eq!(
            calls.iter().filter(|&&call| call == Call::Delete).count(),
            usize::from(expected == State::Deleted)
        );
        if expected == State::Unknown {
            assert!(!calls[prior.len()..].is_empty());
            assert!(
                calls[prior.len()..]
                    .iter()
                    .all(|&call| call == Call::Readback)
            );
        } else {
            assert_eq!(calls, prior);
        }
    }
}

#[tokio::test]
async fn catalog_leaves_journal_directory_and_remote_mutations_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let platform = OfflinePlatform::new(FirstSubmit::Verify);
    let err = platform
        .catalog(Some(Resource::Project), Some("7"))
        .await
        .unwrap_err();
    assert!(matches!(err, PublishError::Capability(_)));
    assert!(platform.calls().is_empty());
    assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
}

struct PassThroughSigner;

impl lychee_publish::platforms::dd::DdSigner for PassThroughSigner {
    fn sign(
        &self,
        url: &url::Url,
        _: Option<&[u8]>,
    ) -> Result<lychee_publish::platforms::dd::SignedRequest, PublishError> {
        Ok(lychee_publish::platforms::dd::SignedRequest {
            url: url.to_string(),
            headers: vec![],
        })
    }
}

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> (String, Vec<u8>) {
    use tokio::io::AsyncReadExt;

    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut buf).await.unwrap();
        if n == 0 {
            return (String::new(), Vec::new());
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let path = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("")
        .to_owned();
    let content_len = head
        .lines()
        .find_map(|line| {
            let (name, val) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| val.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while raw.len() < header_end + content_len {
        let n = stream.read(&mut buf).await.unwrap();
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
    }
    (path, raw[header_end..header_end + content_len].to_vec())
}

async fn write_http_response(stream: &mut tokio::net::TcpStream, body: &[u8]) {
    use tokio::io::AsyncWriteExt;

    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    let _ = stream.shutdown().await;
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 32,
        failure_persistence: None,
        rng_seed: RngSeed::Fixed(0xDD42_6D65_6469_6101),
        ..ProptestConfig::default()
    })]

    /// Mirrors `DdBackupSharePipeline.tla` (`MediaEvidenceMatchesSubmittedForm`,
    /// `MediaUploadedAfterClaimBeforeWrite`, `VerifiedSwapRequiresMatchingRemoteComponents`):
    /// mixing remote image URLs with local image files resolves final URLs before journal claim,
    /// rejects stale URL-only readback across Share, Plugin (metadata & archive), and WeakAura
    /// (update & upload), and settles Verified once merged URLs land.
    #[test]
    fn dd_mixed_media_resolved_evidence_matches_merged_and_rejects_stale(
        resource_idx in 0usize..5,
        existing_count in 0usize..=4,
        file_count in 1usize..=4,
        seed in "[a-z0-9]{3,6}",
    ) {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        use lychee_publish::platforms::dd::Dd;
        use serde_json::Value;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let outcome = rt.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let mut file_paths = Vec::with_capacity(file_count);
            for i in 0..file_count {
                let p = dir.path().join(format!("{seed}-{i}.png"));
                fs::write(&p, b"\x89PNG\r\n\x1a\nprop").unwrap();
                file_paths.push(p.to_string_lossy().into_owned());
            }
            let existing_urls: Vec<String> = (0..existing_count)
                .map(|i| format!("https://uires.w.163.com/img/img/{seed}-keep-{i}"))
                .collect();

            let zip_bytes = {
                let mut cursor = Cursor::new(Vec::new());
                {
                    let mut writer = ZipWriter::new(&mut cursor);
                    writer.start_file("Demo/Demo.toc", SimpleFileOptions::default()).unwrap();
                    use std::io::Write;
                    writer.write_all(b"## Interface: 16001\n## Title: Demo\n").unwrap();
                    writer.finish().unwrap();
                }
                cursor.into_inner()
            };
            let zip_path = dir.path().join("addon.zip");
            fs::write(&zip_path, &zip_bytes).unwrap();
            let wa_path = dir.path().join("aura.txt");
            fs::write(&wa_path, "!WA:2!PropBody").unwrap();

            let (resource, action, target_id, artifact, urls_key, files_key) = match resource_idx {
                0 => (Resource::Share, Action::Update, Some("item-1".into()), None, "display_imgs", "display_img_files"),
                1 => (Resource::Plugin, Action::Update, Some("item-1".into()), None, "detail_imgs", "detail_img_files"),
                2 => (Resource::WeakAura, Action::Update, Some("item-1".into()), None, "display_imgs", "display_img_files"),
                3 => (Resource::Plugin, Action::Upload, None, Some(zip_path.clone()), "detail_imgs", "detail_img_files"),
                _ => (Resource::WeakAura, Action::Upload, None, Some(wa_path.clone()), "display_imgs", "display_img_files"),
            };

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let stale = Arc::new(AtomicBool::new(true));
            let grant_seq = Arc::new(AtomicUsize::new(0));
            let put_count = Arc::new(AtomicUsize::new(0));
            let submitted_urls = Arc::new(Mutex::new(Vec::<String>::new()));

            let stale_srv = Arc::clone(&stale);
            let grant_srv = Arc::clone(&grant_seq);
            let put_srv = Arc::clone(&put_count);
            let sub_srv = Arc::clone(&submitted_urls);
            let base_srv = base.clone();
            let existing_srv = existing_urls.clone();
            let seed_srv = seed.clone();
            let zip_srv = zip_bytes.clone();

            let server_task = tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let (path, body) = read_http_request(&mut stream).await;
                    let route = path.split('?').next().unwrap_or("");
                    if route == "/files/addon.zip" {
                        use tokio::io::AsyncWriteExt;
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            zip_srv.len()
                        );
                        stream.write_all(head.as_bytes()).await.unwrap();
                        stream.write_all(&zip_srv).await.unwrap();
                        let _ = stream.shutdown().await;
                        continue;
                    }
                    let payload = match route {
                        "/file/upload" => {
                            if path.contains("file_type=a19-ui-media") {
                                let n = grant_srv.fetch_add(1, Ordering::SeqCst);
                                json!({
                                    "code": 0,
                                    "result": {
                                        "url": format!("{base_srv}/put/{n}"),
                                        "d_url": format!("{base_srv}/media/{seed_srv}/{n}.png")
                                    }
                                })
                            } else {
                                json!({
                                    "code": 0,
                                    "result": {
                                        "url": format!("{base_srv}/put-addon"),
                                        "d_url": format!("{base_srv}/files/addon.zip")
                                    }
                                })
                            }
                        }
                        "/put-addon" => json!({}),
                        p if p.starts_with("/put/") => {
                            put_srv.fetch_add(1, Ordering::SeqCst);
                            json!({})
                        }
                        "/backup/detail" => json!({
                            "code": 0,
                            "result": {
                                "sn": "b1",
                                "game_type": 7,
                                "is_owner": true,
                                "material": {"items": [{"name": "Icons", "desc": ""}]},
                                "wtf": {"accounts": [{"name": "A", "servers": [{"name": "S", "items": ["Role"]}]}]}
                            }
                        }),
                        "/share/list" => json!({
                            "code": 0,
                            "result": [{"sn": "item-1", "audit_state": "pass"}]
                        }),
                        "/addon/addon_list" | "/wa/list" => json!({"code": 0, "result": []}),
                        "/share/detail" => {
                            let imgs = if stale_srv.load(Ordering::SeqCst) {
                                existing_srv.clone()
                            } else {
                                sub_srv.lock().unwrap().clone()
                            };
                            json!({
                                "code": 0,
                                "result": {
                                    "sn": "item-1",
                                    "game_type": 7,
                                    "is_owner": true,
                                    "audit_state": "pass",
                                    "backup_sn": "b1",
                                    "title": "PropShare",
                                    "brief_desc": "Brief",
                                    "desc": "Desc",
                                    "display_imgs": imgs,
                                    "need_buy": 0,
                                    "material": {"items": [{"name": "Icons", "desc": ""}], "inner_version": {"Icons": 1}},
                                    "wtf": {"accounts": [{"name": "A", "servers": [{"name": "S", "items": ["Role"]}]}]}
                                }
                            })
                        }
                        "/addon/detail_v2" => {
                            let imgs = if stale_srv.load(Ordering::SeqCst) {
                                existing_srv.clone()
                            } else {
                                sub_srv.lock().unwrap().clone()
                            };
                            json!({
                                "code": 0,
                                "result": {
                                    "sn": "item-1",
                                    "name": "PropPlugin",
                                    "game_type": 7,
                                    "is_owner": true,
                                    "detail_imgs": imgs,
                                    "latest_version": {
                                        "sn": "v1",
                                        "version": "1.0.0",
                                        "release_type": 1,
                                        "file_path": format!("{base_srv}/files/addon.zip")
                                    }
                                }
                            })
                        }
                        "/wa/detail" => {
                            let imgs = if stale_srv.load(Ordering::SeqCst) {
                                existing_srv.clone()
                            } else {
                                sub_srv.lock().unwrap().clone()
                            };
                            let ver = if action == Action::Upload
                                || sub_srv.lock().unwrap().is_empty()
                            {
                                "1"
                            } else {
                                "2"
                            };
                            json!({
                                "code": 0,
                                "result": {
                                    "sn": "item-1",
                                    "name": "PropWa",
                                    "game_type": 7,
                                    "is_owner": true,
                                    "version": ver,
                                    "content": "!WA:2!PropBody",
                                    "display_imgs": imgs
                                }
                            })
                        }
                        "/share/modify" | "/addon/modify" | "/addon/create" | "/wa/modify" | "/wa/create" => {
                            let parsed: Value = serde_json::from_slice(&body).unwrap();
                            let urls: Vec<String> = parsed[urls_key]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|v| v.as_str().unwrap().to_owned())
                                .collect();
                            *sub_srv.lock().unwrap() = urls;
                            json!({"code": 0, "result": {"sn": "item-1"}})
                        }
                        other => panic!("unexpected mock route: {other}"),
                    };
                    let bytes = serde_json::to_vec(&payload).unwrap();
                    write_http_response(&mut stream, &bytes).await;
                }
            });

            let dd = Dd::with_endpoint("fixture", &base, PassThroughSigner).unwrap();
            let journal = dir.path().join("journal");
            let engine = PublishEngine::new(&dd, &journal, &[]).unwrap();

            let mut meta = serde_json::Map::new();
            if existing_count > 0 {
                meta.insert(urls_key.into(), json!(existing_urls));
            }
            meta.insert(files_key.into(), json!(file_paths));
            match (resource, action) {
                (Resource::Plugin, Action::Upload) => {
                    meta.insert("name".into(), json!("PropPlugin"));
                    meta.insert("version".into(), json!("1.0.0"));
                }
                (Resource::WeakAura, Action::Upload) => {
                    meta.insert("name".into(), json!("PropWa"));
                    meta.insert("version".into(), json!("1"));
                }
                (Resource::WeakAura, Action::Update) => {
                    meta.insert("version".into(), json!("2"));
                }
                _ => {}
            }
            let req = PublishRequest {
                op_id: format!("op-prop-{seed}-{resource_idx}"),
                platform: PlatformId::Dd,
                action,
                target: Target {
                    project: "7".into(),
                    resource,
                    id: target_id,
                },
                artifact,
                backup_output: None,
                metadata: Value::Object(meta),
            };

            let Run::Execute(first) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
                panic!("expected execute");
            };
            let claim_text = fs::read_dir(&journal)
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.path().join("submitted.json"))
                .find(|path| path.is_file())
                .map(|path| fs::read_to_string(path).unwrap())
                .unwrap();
            stale.store(false, Ordering::SeqCst);
            let settled = engine.status(&req.op_id).await.unwrap();
            let puts = put_count.load(Ordering::SeqCst);
            let sent_len = submitted_urls.lock().unwrap().len();
            server_task.abort();
            (first.operation.state, settled.operation.state, claim_text, puts, sent_len)
        });

        prop_assert_eq!(outcome.0, State::Unknown);
        prop_assert_eq!(outcome.1, State::Verified);
        prop_assert!(outcome.2.contains("\"resolved\""));
        prop_assert_eq!(outcome.3, file_count);
        prop_assert_eq!(outcome.4, existing_count + file_count);
    }
}
