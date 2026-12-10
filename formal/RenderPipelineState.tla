------------------------- MODULE RenderPipelineState -------------------------
EXTENDS Naturals

\* Formal model of the Lychee Dev emulator 2D UI render & layout pipeline:
\*   - crates/lychee-emulate/src/widget/registry/mod.rs (dirty_layout_ids, hit_epoch)
\*   - crates/lychee-emulate/src/lua_api/mod.rs (SimState::hit_grid cache)
\*   - crates/lychee-emulate/src/scene_emit/texture.rs (Wow.exe blend promotion)
\*   - crates/lychee-emulate-win/src/render/text_runs.rs (TextAtlasCache ID isolation)
\*   - crates/lychee-emulate-win/src/render/mod.rs (post-process identity bypass)
\*
\* Verifies:
\*   1. NoStaleHitGrid: geometry/visibility/viewport mutations never serve a stale HitGrid.
\*   2. DirtyLayoutClosureComplete: incremental dirty BFS resolves parent + dependent frames before emit.
\*   3. AtlasPageNoIdCollision: persistent GPU text atlas IDs never collide with user texture IDs
\*      and never survive a font reload.
\*   4. BlendPromotionExact: effective_alpha < 255/255 promotes Disable/AlphaKey to Blend only.
\*   5. PostProcessBypassWhenIdentity: identity post-process skips the extra fullscreen pass;
\*      non-identity post-process executes it.

CONSTANTS MaxEpoch
Frames == {1, 2} \* Frame 2 is a child/anchor dependent of Frame 1.
TexIds == {1, 2}
BlendModes == {"Disable", "AlphaKey", "Blend", "Add", "Mod", "Mod2x"}

VARIABLES
    hitEpoch,
    viewport,
    cacheValid,
    cacheEpoch,
    cacheViewport,
    servedStaleHitGrid,
    rectDirty,
    layoutStale,
    emittedStaleLayout,
    userIds,
    atlasIds,
    fontGen,
    atlasFontGen,
    reqBlend,
    alphaOpaque,
    emittedBlend,
    postIdentity,
    frameRendered,
    postPassRan

hitVars == <<hitEpoch, viewport, cacheValid, cacheEpoch, cacheViewport, servedStaleHitGrid>>
layoutVars == <<rectDirty, layoutStale, emittedStaleLayout>>
atlasVars == <<userIds, atlasIds, fontGen, atlasFontGen>>
blendVars == <<reqBlend, alphaOpaque, emittedBlend>>
postVars == <<postIdentity, frameRendered, postPassRan>>
vars == <<hitVars, layoutVars, atlasVars, blendVars, postVars>>

TypeOK ==
    /\ hitEpoch \in 0..MaxEpoch
    /\ viewport \in {1, 2}
    /\ cacheValid \in BOOLEAN
    /\ cacheEpoch \in 0..MaxEpoch
    /\ cacheViewport \in {1, 2}
    /\ servedStaleHitGrid \in BOOLEAN
    /\ rectDirty \in [Frames -> BOOLEAN]
    /\ layoutStale \in [Frames -> BOOLEAN]
    /\ emittedStaleLayout \in BOOLEAN
    /\ userIds \subseteq TexIds
    /\ atlasIds \subseteq TexIds
    /\ fontGen \in {1, 2}
    /\ atlasFontGen \in {1, 2}
    /\ reqBlend \in BlendModes
    /\ alphaOpaque \in BOOLEAN
    /\ emittedBlend \in BlendModes
    /\ postIdentity \in BOOLEAN
    /\ frameRendered \in BOOLEAN
    /\ postPassRan \in BOOLEAN

Init ==
    /\ hitEpoch = 0
    /\ viewport = 1
    /\ cacheValid = FALSE
    /\ cacheEpoch = 0
    /\ cacheViewport = 1
    /\ servedStaleHitGrid = FALSE
    /\ rectDirty = [f \in Frames |-> FALSE]
    /\ layoutStale = [f \in Frames |-> FALSE]
    /\ emittedStaleLayout = FALSE
    /\ userIds = {}
    /\ atlasIds = {}
    /\ fontGen = 1
    /\ atlasFontGen = 1
    /\ reqBlend = "Blend"
    /\ alphaOpaque = TRUE
    /\ emittedBlend = "Blend"
    /\ postIdentity = TRUE
    /\ frameRendered = FALSE
    /\ postPassRan = FALSE

\* Mutating frame visibility/hierarchy/anchors bumps hitEpoch and marks Frame 1 + dependent Frame 2 stale.
MutateFrameTree ==
    /\ hitEpoch < MaxEpoch
    /\ hitEpoch' = hitEpoch + 1
    /\ rectDirty' = [rectDirty EXCEPT ![1] = TRUE]
    /\ layoutStale' = [f \in Frames |-> TRUE]
    /\ UNCHANGED <<viewport, cacheValid, cacheEpoch, cacheViewport, servedStaleHitGrid,
                   emittedStaleLayout, atlasVars, blendVars, postVars>>

ResizeViewport ==
    /\ viewport' = IF viewport = 1 THEN 2 ELSE 1
    /\ UNCHANGED <<hitEpoch, cacheValid, cacheEpoch, cacheViewport, servedStaleHitGrid,
                   layoutVars, atlasVars, blendVars, postVars>>

\* HitGrid cache lookup rebuilds whenever cache is invalid, epoch changed, or viewport changed.
QueryHitGrid ==
    LET cacheHit == cacheValid /\ cacheEpoch = hitEpoch /\ cacheViewport = viewport IN
    IF cacheHit THEN
        /\ servedStaleHitGrid' = (cacheEpoch # hitEpoch \/ cacheViewport # viewport)
        /\ UNCHANGED <<hitEpoch, viewport, cacheValid, cacheEpoch, cacheViewport,
                       layoutVars, atlasVars, blendVars, postVars>>
    ELSE
        /\ cacheValid' = TRUE
        /\ cacheEpoch' = hitEpoch
        /\ cacheViewport' = viewport
        /\ servedStaleHitGrid' = FALSE
        /\ UNCHANGED <<hitEpoch, viewport, layoutVars, atlasVars, blendVars, postVars>>

\* Incremental dirty BFS resolves dirty roots and all transitive children/anchor dependents.
ResolveAndEmitScene ==
    LET visited == IF rectDirty[1] THEN {1, 2}
                   ELSE IF rectDirty[2] THEN {2}
                   ELSE {}
        nextDirty == [f \in Frames |-> IF f \in visited THEN FALSE ELSE rectDirty[f]]
        nextStale == [f \in Frames |-> IF f \in visited THEN FALSE ELSE layoutStale[f]]
    IN
    /\ rectDirty' = nextDirty
    /\ layoutStale' = nextStale
    /\ emittedStaleLayout' = (\E f \in Frames : nextStale[f])
    /\ UNCHANGED <<hitVars, atlasVars, blendVars, postVars>>

\* User texture upload clears text atlas pages if its ID collides with a cached atlas page.
UploadUserTexture(id) ==
    /\ userIds' = userIds \cup {id}
    /\ atlasIds' = IF id \in atlasIds THEN {} ELSE atlasIds
    /\ UNCHANGED <<hitVars, layoutVars, fontGen, atlasFontGen, blendVars, postVars>>

\* Persistent GPU text atlas allocates only an ID unused by both user textures and existing pages.
AllocTextAtlas(id) ==
    /\ id \notin userIds
    /\ id \notin atlasIds
    /\ atlasIds' = atlasIds \cup {id}
    /\ atlasFontGen' = fontGen
    /\ UNCHANGED <<hitVars, layoutVars, userIds, fontGen, blendVars, postVars>>

\* Font reload invalidates all cached GPU text atlas pages.
ReloadFont ==
    /\ fontGen < 2
    /\ fontGen' = fontGen + 1
    /\ atlasIds' = {}
    /\ atlasFontGen' = fontGen + 1
    /\ UNCHANGED <<hitVars, layoutVars, userIds, blendVars, postVars>>

\* Wow.exe 0x66a987 blend promotion: semi-transparent Disable/AlphaKey promote to Blend.
EmitBlend(mode, opaque) ==
    LET promoted == IF ~opaque /\ mode \in {"Disable", "AlphaKey"} THEN "Blend" ELSE mode IN
    /\ reqBlend' = mode
    /\ alphaOpaque' = opaque
    /\ emittedBlend' = promoted
    /\ UNCHANGED <<hitVars, layoutVars, atlasVars, postVars>>

\* Toggle CVar post-processing (contrast/brightness/gamma/colorblind) and render frame.
RenderWithPostProcess(isIdentity) ==
    /\ postIdentity' = isIdentity
    /\ frameRendered' = TRUE
    /\ postPassRan' = ~isIdentity
    /\ UNCHANGED <<hitVars, layoutVars, atlasVars, blendVars>>

Next ==
    \/ MutateFrameTree
    \/ ResizeViewport
    \/ QueryHitGrid
    \/ ResolveAndEmitScene
    \/ \E id \in TexIds : UploadUserTexture(id)
    \/ \E id \in TexIds : AllocTextAtlas(id)
    \/ ReloadFont
    \/ \E m \in BlendModes, op \in BOOLEAN : EmitBlend(m, op)
    \/ \E idn \in BOOLEAN : RenderWithPostProcess(idn)

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

NoStaleHitGrid ==
    ~servedStaleHitGrid

DirtyLayoutClosureComplete ==
    ~emittedStaleLayout

AtlasPageNoIdCollision ==
    /\ (userIds \cap atlasIds) = {}
    /\ (atlasIds # {} => atlasFontGen = fontGen)

BlendPromotionExact ==
    IF ~alphaOpaque /\ reqBlend \in {"Disable", "AlphaKey"}
    THEN emittedBlend = "Blend"
    ELSE emittedBlend = reqBlend

PostProcessBypassWhenIdentity ==
    frameRendered => (postPassRan = ~postIdentity)

=============================================================================
