------------------------ MODULE SourceContextLookup ------------------------
EXTENDS Integers

\* Formal specification of `lycheedev source context` symbol lookup precedence
\* and observable CLI JSON outcome contract:
\*   - Rust implementation:
\*       crates/lychee-source/src/ops/context.rs (`resolve_context`, `context`)
\*       crates/lychee-source/src/ops.rs (`resolve_alias`, `Lookups::builtin_api`)
\*       crates/lychee-wow-lua/src/builtins.rs (`builtin_typedefs`, `builtin_records`)
\*   - Observable CLI JSON mapping:
\*       resolution                 <-> data.resolution ("exact"|"alias"|"ambiguous"|"fuzzy"|"not_found")
\*       resultSource               <-> data.signatures[*].path / data.declarations[*].path
\*       declLayer                  <-> data.declarations[*].layer ("exact"|"declaration")
\*       candidatesPresent          <-> Len(data.candidates) > 0
\*       nameOverwrittenByCandidate <-> data.name # normalized (for non-alias outcomes)
\*
\* Lookup cascade modeled:
\*   1. StepCheckExact: snapshot API > builtin fn > builtin typedef (e.g. AuraData) > snapshot decl
\*   2. StepCheckAlias: validated deterministic alias (Enum/Constants kind+member, widget, inherited mixin)
\*   3. StepCheckBare:  qualified member suffix fallback (`*.<name>`) -> ambiguous (>1) or fuzzy (1)
\*   4. StepCheckFuzzy: substring family fallback -> fuzzy, else not_found

VARIABLES
    \* Scenario inputs chosen nondeterministically in Init (immutable during a run)
    hasSnapshotApi,
    hasBuiltinFn,
    hasBuiltinType,
    hasSnapshotDecl,
    hasValidAlias,
    hasInvalidAliasTarget,
    bareMembers,
    hasFuzzyFamily,
    \* Lookup pipeline state and observable CLI output fields
    phase,
    resolution,
    resultSource,
    declLayer,
    candidatesPresent,
    nameOverwrittenByCandidate,
    enteredFuzzy

inputs == <<hasSnapshotApi, hasBuiltinFn, hasBuiltinType, hasSnapshotDecl,
            hasValidAlias, hasInvalidAliasTarget, bareMembers, hasFuzzyFamily>>

outputs == <<phase, resolution, resultSource, declLayer, candidatesPresent,
             nameOverwrittenByCandidate, enteredFuzzy>>

vars == <<hasSnapshotApi, hasBuiltinFn, hasBuiltinType, hasSnapshotDecl,
          hasValidAlias, hasInvalidAliasTarget, bareMembers, hasFuzzyFamily,
          phase, resolution, resultSource, declLayer, candidatesPresent,
          nameOverwrittenByCandidate, enteredFuzzy>>

TypeOK ==
    /\ hasSnapshotApi \in BOOLEAN
    /\ hasBuiltinFn \in BOOLEAN
    /\ hasBuiltinType \in BOOLEAN
    /\ hasSnapshotDecl \in BOOLEAN
    /\ hasValidAlias \in BOOLEAN
    /\ hasInvalidAliasTarget \in BOOLEAN
    /\ bareMembers \in 0..2
    /\ hasFuzzyFamily \in BOOLEAN
    /\ phase \in {"check_exact", "check_alias", "check_bare", "check_fuzzy", "done"}
    /\ resolution \in {"pending", "exact", "alias", "ambiguous", "fuzzy", "not_found"}
    /\ resultSource \in {"none", "snapshot_api", "builtin_fn", "builtin_type",
                         "snapshot_decl", "alias_target", "bare_members", "fuzzy_family"}
    /\ declLayer \in {"none", "exact", "declaration"}
    /\ candidatesPresent \in BOOLEAN
    /\ nameOverwrittenByCandidate \in BOOLEAN
    /\ enteredFuzzy \in BOOLEAN

Init ==
    /\ hasSnapshotApi \in BOOLEAN
    /\ hasBuiltinFn \in BOOLEAN
    /\ hasBuiltinType \in BOOLEAN
    /\ hasSnapshotDecl \in BOOLEAN
    /\ hasValidAlias \in BOOLEAN
    /\ hasInvalidAliasTarget \in BOOLEAN
    /\ bareMembers \in 0..2
    /\ hasFuzzyFamily \in BOOLEAN
    /\ phase = "check_exact"
    /\ resolution = "pending"
    /\ resultSource = "none"
    /\ declLayer = "none"
    /\ candidatesPresent = FALSE
    /\ nameOverwrittenByCandidate = FALSE
    /\ enteredFuzzy = FALSE

\* Step 1 (context.rs `resolve_context` exact branch + signature/decl collection):
\* Exact snapshot API always takes precedence over builtins; builtin typedefs (AuraData,
\* UnitToken, SpellIdentifier, ...) are checked here so they never fall into fuzzy search.
StepCheckExact ==
    /\ phase = "check_exact"
    /\ UNCHANGED inputs
    /\ IF hasSnapshotApi THEN
          /\ phase' = "done"
          /\ resolution' = "exact"
          /\ resultSource' = "snapshot_api"
          /\ declLayer' = "exact"
          /\ candidatesPresent' = FALSE
          /\ nameOverwrittenByCandidate' = FALSE
          /\ enteredFuzzy' = FALSE
       ELSE IF hasBuiltinFn THEN
          /\ phase' = "done"
          /\ resolution' = "exact"
          /\ resultSource' = "builtin_fn"
          /\ declLayer' = IF hasSnapshotDecl THEN "exact" ELSE "none"
          /\ candidatesPresent' = FALSE
          /\ nameOverwrittenByCandidate' = FALSE
          /\ enteredFuzzy' = FALSE
       ELSE IF hasBuiltinType THEN
          /\ phase' = "done"
          /\ resolution' = "exact"
          /\ resultSource' = "builtin_type"
          /\ declLayer' = IF hasSnapshotDecl THEN "exact" ELSE "none"
          /\ candidatesPresent' = FALSE
          /\ nameOverwrittenByCandidate' = FALSE
          /\ enteredFuzzy' = FALSE
       ELSE IF hasSnapshotDecl THEN
          /\ phase' = "done"
          /\ resolution' = "exact"
          /\ resultSource' = "snapshot_decl"
          /\ declLayer' = "exact"
          /\ candidatesPresent' = FALSE
          /\ nameOverwrittenByCandidate' = FALSE
          /\ enteredFuzzy' = FALSE
       ELSE
          /\ phase' = "check_alias"
          /\ UNCHANGED <<resolution, resultSource, declLayer, candidatesPresent,
                         nameOverwrittenByCandidate, enteredFuzzy>>

\* Step 2 (ops.rs `resolve_alias`):
\* Only validated legal aliases resolve (Enum->enumeration + valid member, Constants->constants,
\* widget method/class, inherited mixin method). Wrong-kind or missing-member targets never resolve.
StepCheckAlias ==
    /\ phase = "check_alias"
    /\ UNCHANGED inputs
    /\ IF hasValidAlias THEN
          /\ phase' = "done"
          /\ resolution' = "alias"
          /\ resultSource' = "alias_target"
          /\ declLayer' = "exact"
          /\ candidatesPresent' = FALSE
          /\ nameOverwrittenByCandidate' = FALSE
          /\ enteredFuzzy' = FALSE
       ELSE
          /\ phase' = "check_bare"
          /\ UNCHANGED <<resolution, resultSource, declLayer, candidatesPresent,
                         nameOverwrittenByCandidate, enteredFuzzy>>

\* Step 3 (context.rs qualified member suffix fallback `*.<name>`):
\* Multiple matches -> "ambiguous"; single match -> "fuzzy".
\* Declarations use non-exact MatchLayer::Declaration and data.name stays queried symbol.
StepCheckBare ==
    /\ phase = "check_bare"
    /\ UNCHANGED inputs
    /\ IF bareMembers > 0 THEN
          /\ phase' = "done"
          /\ resolution' = IF bareMembers > 1 THEN "ambiguous" ELSE "fuzzy"
          /\ resultSource' = "bare_members"
          /\ declLayer' = "declaration"
          /\ candidatesPresent' = TRUE
          /\ nameOverwrittenByCandidate' = FALSE
          /\ enteredFuzzy' = TRUE
       ELSE
          /\ phase' = "check_fuzzy"
          /\ UNCHANGED <<resolution, resultSource, declLayer, candidatesPresent,
                         nameOverwrittenByCandidate, enteredFuzzy>>

\* Step 4 (context.rs substring family fallback or not_found):
\* Related templates/tables/frames -> "fuzzy" with non-exact layer and explicit candidates;
\* otherwise -> "not_found" with empty candidates and no declarations.
StepCheckFuzzy ==
    /\ phase = "check_fuzzy"
    /\ UNCHANGED inputs
    /\ IF hasFuzzyFamily THEN
          /\ phase' = "done"
          /\ resolution' = "fuzzy"
          /\ resultSource' = "fuzzy_family"
          /\ declLayer' = "declaration"
          /\ candidatesPresent' = TRUE
          /\ nameOverwrittenByCandidate' = FALSE
          /\ enteredFuzzy' = TRUE
       ELSE
          /\ phase' = "done"
          /\ resolution' = "not_found"
          /\ resultSource' = "none"
          /\ declLayer' = "none"
          /\ candidatesPresent' = FALSE
          /\ nameOverwrittenByCandidate' = FALSE
          /\ enteredFuzzy' = FALSE

Done ==
    /\ phase = "done"
    /\ UNCHANGED vars

Next ==
    \/ StepCheckExact
    \/ StepCheckAlias
    \/ StepCheckBare
    \/ StepCheckFuzzy
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---- Safety Invariants ----

\* 1. Any exact symbol (snapshot API, builtin fn, builtin typedef like AuraData, or snapshot decl)
\*    resolves directly as "exact" and NEVER falls into bare-member or fuzzy fallback.
ExactTypeNeverFallsIntoFuzzy ==
    (phase = "done" /\ (hasSnapshotApi \/ hasBuiltinFn \/ hasBuiltinType \/ hasSnapshotDecl))
        => (resolution = "exact" /\ ~enteredFuzzy)

\* 2. When a snapshot explicitly documents an API symbol, snapshot API takes precedence over builtins.
SnapshotApiPrecedesBuiltin ==
    (phase = "done" /\ hasSnapshotApi) => (resultSource = "snapshot_api")

\* 3. Bare-member and substring family candidates are NEVER reported as exact hits,
\*    never receive MatchLayer::Exact, always populate candidates, and never overwrite data.name.
FuzzyNeverReportedAsExact ==
    (resultSource \in {"bare_members", "fuzzy_family"})
        => (   resolution \in {"ambiguous", "fuzzy"}
            /\ declLayer = "declaration"
            /\ candidatesPresent
            /\ ~nameOverwrittenByCandidate)

\* 4. Wrong-kind or missing-member Enum/Constants aliases never falsely resolve as alias or exact.
InvalidAliasNeverResolvesAsAlias ==
    (phase = "done"
     /\ hasInvalidAliasTarget
     /\ ~hasValidAlias
     /\ ~hasSnapshotApi
     /\ ~hasBuiltinFn
     /\ ~hasBuiltinType
     /\ ~hasSnapshotDecl)
        => (resolution \notin {"exact", "alias"})

\* 5. Every terminal outcome is unambiguously distinguishable from CLI JSON fields alone.
OutcomeDistinguishableInJson ==
    (phase = "done") =>
        /\ (resolution = "exact" =>
                ~candidatesPresent
                /\ resultSource \in {"snapshot_api", "builtin_fn", "builtin_type", "snapshot_decl"})
        /\ (resolution = "alias" =>
                ~candidatesPresent
                /\ resultSource = "alias_target"
                /\ declLayer = "exact")
        /\ (resolution = "ambiguous" =>
                candidatesPresent
                /\ resultSource = "bare_members"
                /\ bareMembers > 1)
        /\ (resolution = "fuzzy" =>
                candidatesPresent
                /\ resultSource \in {"bare_members", "fuzzy_family"})
        /\ (resolution = "not_found" =>
                ~candidatesPresent
                /\ resultSource = "none"
                /\ declLayer = "none")

=============================================================================
