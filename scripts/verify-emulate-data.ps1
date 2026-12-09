#requires -Version 7.0
[CmdletBinding()]
param(
    [ValidateSet('all', 'global-colors', 'item-spec', 'blp2')]
    [string]$Suite = 'all',
    [string]$UpstreamZip
)
$ErrorActionPreference = 'Stop'
if ($UpstreamZip) { $UpstreamZip = (Resolve-Path -LiteralPath $UpstreamZip).Path }
$sample = @{}
function Invoke-DataTests([string]$Filter) {
    $output = & cargo test -p lychee-data -- $Filter --nocapture 2>&1
    if ($LASTEXITCODE -ne 0) { throw ($output -join [Environment]::NewLine) }
    $passed = 0
    foreach ($line in $output) {
        if ("$line" -match '^test result: ok\. (\d+) passed') { $passed += [int]$Matches[1] }
        if ("$line" -match '^(GLOBAL_COLOR_SAMPLE|ITEM_SPEC_SAMPLE)=(.+)$') {
            $sample[$Matches[1]] = ConvertFrom-Json -AsHashtable -NoEnumerate $Matches[2]
        }
    }
    if (!$passed) { throw "No tests matched $Filter" }
    Write-Host "PASS $Filter ($passed tests)"
}
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    switch ($Suite) {
        'all'          { Invoke-DataTests 'emulate_proj'; Invoke-DataTests 'blp2' }
        'global-colors'{ Invoke-DataTests 'emulate_proj_global_colors' }
        'item-spec'    { Invoke-DataTests 'emulate_proj_item_spec' }
        'blp2'         { Invoke-DataTests 'blp2' }
    }
    if ($UpstreamZip -and $Suite -ne 'blp2') {
        $samples = ConvertTo-Json -Compress -Depth 10 $sample
        $encoded = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($samples))
        @'
import ast
import base64
import csv
import hashlib
import io
import json
import re
import sys
from zipfile import ZipFile

path, suite, encoded = sys.argv[1:]
actual = json.loads(base64.b64decode(encoded))
prefix = "wow-ui-sim-1e975edc010e75632ada2db31d5f74c70950dd99/"
with ZipFile(path) as archive:
    def read(name):
        return archive.read(prefix + name).decode("utf-8")

    if suite in ("all", "global-colors"):
        root = "data/db2/retail-12.1.5.70783/GlobalColor"
        csv_rows = list(csv.DictReader(io.StringIO(read(root + ".csv"))))
        evidence = json.loads(read(root + ".provenance.json"))["db2"]
        copies = {row["new_id"] for row in evidence["copy_record_pairs"]}
        winners = {}
        for row in sorted(csv_rows, key=lambda r: (int(r["ID"]) in copies, int(r["ID"]))):
            winners.setdefault(row["LuaConstantName"], (int(row["ID"]), int(row["Color"]) & 0xffffffff))
        expected = [(i, tag, c) for tag, (i, c) in sorted(winners.items(), key=lambda kv: kv[0].encode())]
        rust = read("crates/sim-data-profile/data/global_colors_retail.rs")
        generated = [(int(i), tag, int(c,16)) for i, tag, c in re.findall(
            r'id: (\d+), base_tag: "([^"]*)", packed_color: (0x[0-9a-fA-F]+)', rust)]
        if expected != generated:
            raise ValueError("GlobalColor CSV feed differs from the locked generator output")
        sample = sorted([i,c] for i, _, c in expected if i in (1,2,4))
        digest = hashlib.sha256(json.dumps(sample, separators=(",",":")).encode()).hexdigest()
        if sample != actual["GLOBAL_COLOR_SAMPLE"] or digest != "d1699758e2850822dd5f8e05b548f0f4481de2f16bab03bb54ac76fea1464fa2":
            raise ValueError(f"GlobalColor projection differs: {sample}, sha256={digest}")
        print(f"PASS GlobalColor oracle ({len(expected)} upstream rows, 3 projected samples), sha256={digest}")

    if suite in ("all", "item-spec"):
        generated = read("crates/sim-data/data/item_spec_inputs.rs")
        expected = {}
        for section in generated.split("pub static ")[1:]:
            name = section.partition(":")[0].lower()
            rows = []
            for line in section.splitlines()[1:]:
                if line.strip() == "];":
                    break
                if name == "items" and not re.match(r"\s*\((25|37|12185),",line):
                    continue
                if name == "rules" and len(rows) >= 2:
                    break
                if name == "overrides" and not re.match(r"\s*\((0, 0|1173, 10[23])\)",line):
                    continue
                if name == "spec_classes" and len(rows) >= 2:
                    break
                row = list(ast.literal_eval(line.strip().rstrip(",").replace("true","True").replace("false","False")))
                if name != "overrides" or row not in rows:
                    rows.append(row)
            expected[name] = rows
        if expected != actual["ITEM_SPEC_SAMPLE"]:
            raise ValueError(f"ItemSpec vectors differ: {actual['ITEM_SPEC_SAMPLE']} != {expected}")
        print("PASS item_spec_inputs oracle (3 items, 2 rules, 3 overrides, 2 spec classes)")
'@ | python - $UpstreamZip $Suite $encoded
        if ($LASTEXITCODE -ne 0) { throw 'Pinned upstream comparison failed' }
    }
} finally {
    Pop-Location
}
