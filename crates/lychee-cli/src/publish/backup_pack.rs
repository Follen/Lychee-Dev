use super::{CliError, Result, checked_output, read_json_detailed};
use crate::cache;
use clap::{Args, ValueEnum};
use lychee_core::resolve_product;
use lychee_publish::platforms::dd::backup::{
    DdBackupPackReport, DdBackupPackSpec, DdBackupScanReport, DdWtfAccountSpec, DdWtfRoleSpec,
    game_type_for_product, pack_dd_backup, scan_dd_backup_root,
};
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Copy, Default, ValueEnum, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum PackPlatform {
    #[default]
    Dd,
}

#[derive(Args, Deserialize, JsonSchema)]
pub(super) struct BackupPackInput {
    /// Backup format to generate (dd).
    #[arg(long, default_value = "dd")]
    #[serde(default)]
    platform: PackPlatform,
    /// WoW flavor directory containing Interface, Fonts or WTF.
    #[arg(long, conflicts_with = "client")]
    root: Option<PathBuf>,
    /// Product code or alias. Defaults to the flavor folder's product, then retail.
    #[arg(long)]
    product: Option<String>,
    /// Installed WoW root or flavor directory.
    #[arg(long)]
    client: Option<PathBuf>,
    /// Positive DD game type, overriding the product mapping.
    #[arg(long)]
    game_type: Option<u64>,
    /// Optional backup name, up to 14 characters.
    #[arg(long)]
    name: Option<String>,
    /// Destination ZIP outside the game installation.
    #[arg(long, conflicts_with = "scan_only")]
    output: Option<PathBuf>,
    /// List available selections without writing a ZIP.
    #[arg(long)]
    #[serde(default)]
    scan_only: bool,
    /// Include all components and WTF root files. Unclassified addons become unknown addons.
    #[arg(long)]
    #[serde(default)]
    all: bool,
    /// Addon directory to classify as known. Repeat for multiple addons.
    #[arg(long)]
    #[serde(default)]
    known_addon: Vec<String>,
    /// Addon directory to classify as unknown. Repeat for multiple addons.
    #[arg(long)]
    #[serde(default)]
    unknown_addon: Vec<String>,
    /// Material entry under Interface. Repeat for multiple entries.
    #[arg(long)]
    #[serde(default)]
    material: Vec<String>,
    /// Font filename under Fonts. Repeat for multiple fonts.
    #[arg(long)]
    #[serde(default)]
    font: Vec<String>,
    /// Include account common files and all roles unless specific roles are selected for this account.
    #[arg(long)]
    #[serde(default)]
    wtf_account: Vec<String>,
    /// Include a role and common files using account/server/name. Repeat for multiple roles.
    #[arg(long)]
    #[serde(default)]
    wtf_role: Vec<String>,
    /// Include regular files immediately under WTF.
    #[arg(long)]
    #[serde(default)]
    include_wtf_root: bool,
    /// Read a complete DD pack specification from this JSON file.
    #[arg(long, conflicts_with_all=["root","client","product","game_type","name","output","all","known_addon","unknown_addon","material","font","wtf_account","wtf_role","include_wtf_root"])]
    spec: Option<PathBuf>,
    /// Additional protected game root. Repeat for multiple roots.
    #[arg(long)]
    #[serde(default)]
    game_root: Vec<PathBuf>,
}

pub(super) fn spec_schema() -> BTreeMap<&'static str, serde_json::Value> {
    BTreeMap::from([("spec", schema_for!(DdBackupPackSpec).to_value())])
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum BackupPackOutput {
    Scan(DdBackupScanReport),
    Packed(Box<DdBackupPackReport>),
}

fn account_specs(names: Vec<String>, roles: Vec<String>) -> Result<Vec<DdWtfAccountSpec>> {
    let mut accounts = BTreeMap::new();
    let make = |account: String| DdWtfAccountSpec {
        account,
        include_common: true,
        all_roles: true,
        roles: vec![],
    };
    for name in names {
        if accounts.insert(name.to_lowercase(), make(name)).is_some() {
            return Err(CliError::args("duplicate --wtf-account"));
        }
    }
    for role in roles {
        let parts: Vec<_> = role.split('/').collect();
        let [account, server, name] = parts.as_slice() else {
            return Err(CliError::args("--wtf-role requires account/server/name"));
        };
        let entry = accounts
            .entry(account.to_lowercase())
            .or_insert_with(|| make(account.to_string()));
        entry.all_roles = false;
        entry.roles.push(DdWtfRoleSpec {
            server: server.to_string(),
            name: name.to_string(),
        });
    }
    Ok(accounts.into_values().collect())
}
pub(super) fn backup_pack(input: BackupPackInput) -> Result<BackupPackOutput> {
    let mut spec = if let Some(path) = input.spec {
        read_json_detailed::<DdBackupPackSpec>(&path, "--spec", false, None)?
    } else {
        let inferred = input
            .root
            .as_deref()
            .or(input.client.as_deref())
            .and_then(cache::infer_product_from_path);
        let product = resolve_product(
            input
                .product
                .as_deref()
                .or(inferred.and_then(|p| p.product.map(|id| id.as_str())))
                .unwrap_or("retail"),
        )?;
        let root = if let Some(root) = input.root {
            root
        } else {
            let client = input
                .client
                .or_else(cache::discover_wow_root)
                .ok_or_else(|| {
                    CliError::args("specify --root or --client to locate the WoW flavor directory")
                })?;
            if client
                .file_name()
                .is_some_and(|p| p.eq_ignore_ascii_case(product.folder))
                || client.join("Interface").is_dir()
                || client.join("WTF").is_dir()
                || client.join("Fonts").is_dir()
            {
                client
            } else {
                client.join(product.folder)
            }
        };
        if input.scan_only {
            return Ok(BackupPackOutput::Scan(scan_dd_backup_root(&root)?));
        }
        DdBackupPackSpec {
            root,
            game_type: input
                .game_type
                .unwrap_or_else(|| game_type_for_product(product.id)),
            name: input.name,
            output: input
                .output
                .ok_or_else(|| CliError::args("specify --output to write a DD backup ZIP"))?,
            all: input.all,
            known_addons: input.known_addon,
            unknown_addons: input.unknown_addon,
            materials: input.material,
            fonts: input.font,
            wtf_accounts: account_specs(input.wtf_account, input.wtf_role)?,
            include_wtf_root: input.include_wtf_root,
        }
    };
    if input.scan_only {
        return Ok(BackupPackOutput::Scan(scan_dd_backup_root(&spec.root)?));
    }
    spec.output = checked_output(&spec.output, input.game_root.clone())?;
    Ok(BackupPackOutput::Packed(Box::new(pack_dd_backup(
        &spec,
        &input.game_root,
    )?)))
}
