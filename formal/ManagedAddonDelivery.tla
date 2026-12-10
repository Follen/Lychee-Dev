----------------------- MODULE ManagedAddonDelivery -----------------------
EXTENDS FiniteSets

\* Two installations attempts on one client directory and one representative
\* mailbox slot. A and B denote distinct connections and envelope digests.
\* The OS lease, directory renames and journal/metadata replacements are atomic.
\* Crashes drop volatile staging and the lease, preserving the disk image.
Actors == {"A", "B"}
VARIABLES initialAddon, initialSlot, addon, payload, installers, guard, owner,
          slot, backup, staged, journal, excess, initialExcess
disk == <<addon, payload, owner, slot, backup, journal, excess>>
volatile == <<installers, guard, staged>>
origin == <<initialAddon, initialSlot, initialExcess>>
vars == <<origin, disk, volatile>>

Init ==
    /\ initialAddon \in {"absent", "manual", "old"}
    /\ initialSlot \in {"absent", "manual", "damaged", "inert", "foreign"}
    /\ initialExcess \in {"manual", "managed"}
    /\ addon = initialAddon /\ slot = initialSlot /\ excess = initialExcess
    /\ payload = "old" /\ owner = "none" /\ journal = "none"
    /\ backup = "none" /\ installers = {} /\ guard = "none" /\ staged = FALSE

PrepareInstall(p) ==
    /\ addon = "absent" /\ p \notin installers
    /\ installers' = installers \cup {p}
    /\ UNCHANGED <<disk, guard, staged, origin>>

FirstPublish(p) ==
    /\ p \in installers /\ addon = "absent"
    /\ addon' = "current" /\ payload' = "current"
    /\ installers' = installers \ {p}
    /\ UNCHANGED <<guard, staged, owner, slot, backup, journal, excess, origin>>

\* A manual installer may win while staged trees are still unpublished.
ManualInstall ==
    /\ addon = "absent" /\ addon' = "manual" /\ initialAddon' = "manual"
    /\ UNCHANGED <<payload, owner, slot, backup, journal, excess, volatile,
                   initialSlot, initialExcess>>

Lease(p) ==
    /\ guard = "none" /\ addon \in {"old", "current"}
    /\ guard' = p /\ UNCHANGED <<disk, installers, staged, origin>>

UpgradeFiles ==
    /\ guard \in Actors /\ addon = "old" /\ payload' \in {"partial", "current"}
    /\ UNCHANGED <<addon, owner, slot, backup, journal, excess, volatile, origin>>

CommitMarker ==
    /\ guard \in Actors /\ addon = "old" /\ payload = "current"
    /\ addon' = "current"
    /\ UNCHANGED <<payload, owner, slot, backup, journal, excess, volatile, origin>>

CanRepair == guard \in Actors /\ owner = "none"
StageSlot ==
    /\ CanRepair /\ slot \in {"absent", "damaged"} /\ backup = "none"
    /\ staged' = TRUE
    /\ UNCHANGED <<disk, guard, installers, origin>>

BackUp ==
    /\ staged /\ slot = "damaged" /\ backup = "none"
    /\ backup' = slot /\ slot' = "absent"
    /\ UNCHANGED <<addon, payload, owner, journal, excess, volatile, origin>>

CommitSlot ==
    /\ staged /\ slot = "absent"
    /\ slot' = "inert" /\ staged' = FALSE
    /\ UNCHANGED <<addon, payload, owner, backup, journal, excess, guard, installers, origin>>

RecoverBackup ==
    /\ CanRepair /\ backup # "none" /\ ~staged
    /\ slot' = IF slot = "absent" THEN backup ELSE slot
    /\ backup' = "none"
    /\ UNCHANGED <<addon, payload, owner, journal, excess, volatile, origin>>

CleanExcess ==
    /\ CanRepair /\ excess = "managed" /\ excess' = "absent"
    /\ UNCHANGED <<addon, payload, owner, slot, backup, journal, volatile, origin>>

Claim ==
    /\ guard \in Actors /\ addon = "current" /\ slot = "inert" /\ owner = "none"
    /\ owner' = guard
    /\ UNCHANGED <<addon, payload, slot, backup, journal, excess, volatile, origin>>

PrepareIntent ==
    /\ guard \in Actors /\ owner = guard /\ slot = "inert"
    /\ journal' = guard
    /\ UNCHANGED <<addon, payload, owner, slot, backup, excess, volatile, origin>>

PublishEnvelope ==
    /\ guard \in Actors /\ owner = guard /\ journal = guard /\ slot = "inert"
    /\ slot' = guard
    /\ UNCHANGED <<addon, payload, owner, backup, journal, excess, volatile, origin>>

Retire ==
    /\ guard \in Actors /\ owner = guard /\ journal = guard
    /\ slot' = IF slot = journal THEN "inert" ELSE slot
    /\ journal' = "none"
    /\ UNCHANGED <<addon, payload, owner, backup, excess, volatile, origin>>

Release ==
    /\ guard \in Actors /\ owner = guard /\ journal = "none"
    /\ owner' = "none"
    /\ UNCHANGED <<addon, payload, slot, backup, journal, excess, volatile, origin>>

Leave ==
    /\ guard \in Actors /\ guard' = "none" /\ staged' = FALSE
    /\ UNCHANGED <<disk, installers, origin>>

Next == (\E p \in Actors : PrepareInstall(p) \/ FirstPublish(p) \/ Lease(p))
        \/ ManualInstall \/ UpgradeFiles \/ CommitMarker \/ StageSlot \/ BackUp
        \/ CommitSlot \/ RecoverBackup \/ CleanExcess \/ Claim \/ PrepareIntent
        \/ PublishEnvelope \/ Retire \/ Release \/ Leave
Spec == Init /\ [][Next]_vars

ManualAddonPreserved == initialAddon = "manual" => (addon = "manual" /\ guard = "none")
MarkerCommitsLast == addon = "current" => payload = "current"
ManualSlotPreserved == initialSlot \in {"manual", "foreign"} => slot = initialSlot
BackupRetained == initialSlot = "damaged" /\ slot = "absent" => backup = "damaged"
ManualExcessPreserved == initialExcess = "manual" => excess = "manual"
JournalBeforePublication == slot \in Actors => (slot = journal /\ slot = owner)
OnlyOwnerReleases == [][(owner \in Actors /\ owner' # owner) => guard = owner]_vars
=============================================================================
