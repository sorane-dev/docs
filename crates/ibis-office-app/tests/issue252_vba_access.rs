// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Integration tests for desktop on-demand DLL Access VBA execution (`OP_RUN_ACCESS_MACRO`,
//! GitHub #252 / #320).
//!
//! All VBA execution runs through the dynamically loaded `ibis_vba` library (`vba_loader`), never
//! linking `ibis-vba`, `ibis-vba-access`, or `ibis-vba-runtime` into the app binary (enforced by RT1).

#[path = "../src/tests/vba_dll.rs"]
mod vba_dll;

use ibis_office_xlsx::vba_loader::{self, OwnedVbaSession, VbaCallError};
use serde_json::json;

#[test]
fn desktop_vba_loader_runs_access_macro_adodb_dlookup_and_form_events() {
    let rt = vba_loader::load_from_path(&vba_dll::path()).expect("load ibis_vba DLL");
    let mut sess = rt.new_session().expect("new VBA session");

    let load_req = json!({
        "modules": [
            {
                "name": "SearchMod",
                "kind": "standard",
                "source": r#"
Option Compare Database

Public Function RunSearch() As Long
    Dim cn As ADODB.Connection
    Dim cmd As ADODB.Command
    Dim rs As ADODB.Recordset
    Set cn = CurrentProject.Connection
    Set cmd = New ADODB.Command
    Set rs = New ADODB.Recordset
    Set cmd.ActiveConnection = cn
    cmd.CommandText = "SELECT [glyph], [code] FROM [chars] WHERE [yomi] LIKE '*" & Forms![SearchForm]![Yomi] & "*' ORDER BY [code]"
    rs.Open cmd, , adOpenStatic, adLockOptimistic
    If Not rs.EOF Then
        Forms![SearchForm]![Out1] = rs![glyph].Value
        Forms![SearchForm]![Code1] = rs![code].Value
        Forms![SearchForm]![Out1].FontName = Nz(DLookup("font1", "prefs"))
        RunSearch = 1
    End If
    rs.Close
End Function

Public Function SurrogateHex(cd As Variant) As String
    Dim cp As Long, hi As Long, lo As Long
    cp = CLng("&H" & Trim(CStr(cd))) - &H10000
    hi = (cp \ 1024) + CLng("&HD800")
    lo = (cp Mod 1024) + CLng("&HDC00")
    SurrogateHex = Hex(hi) & Hex(lo)
End Function

Public Sub TryDelete()
    DoCmd.RunSQL "DELETE FROM [chars]"
End Sub
"#
            },
            {
                "name": "Form_Card",
                "kind": "form",
                "source": r#"
Option Compare Database

Private Sub CopyBtn_Click()
    Screen.PreviousControl.SetFocus
    DoCmd.DoMenuItem acFormBar, acEditMenu, 10, , acMenuVer70
    DoCmd.RunMacro "AfterCopy"
End Sub
"#
            }
        ]
    });
    let summary = sess
        .load_modules_json(&load_req)
        .expect("load Access VBA modules into DLL");
    assert_eq!(summary["modules"].as_array().map(Vec::len), Some(2));

    // 1. Run ADODB + DLookup + Forms! + FontName across the dynamic library boundary.
    let res = sess
        .run_access_macro_json(&json!({
            "proc_name": "SearchMod.RunSearch",
            "seed_sql": [
                "CREATE TABLE prefs (font1 TEXT)",
                "INSERT INTO prefs VALUES ('IPAmjMincho')",
                "CREATE TABLE chars (code TEXT, glyph TEXT, yomi TEXT)",
                "INSERT INTO chars VALUES ('MJ001', '漢', 'カン'), ('MJ002', '字', 'ジ')"
            ],
            "read_only": true,
            "forms": [{
                "name": "SearchForm",
                "controls": {
                    "Yomi": { "name": "Yomi", "value": { "t": "Text", "v": "カン" } }
                }
            }],
            "active_form": "SearchForm"
        }))
        .expect("run SearchMod.RunSearch via OP_RUN_ACCESS_MACRO");
    assert_eq!(res["value_text"], "1");
    assert_eq!(
        res["forms"][0]["controls"]["Out1"]["value"],
        json!({ "t": "Text", "v": "漢" })
    );
    assert_eq!(
        res["forms"][0]["controls"]["Code1"]["value"],
        json!({ "t": "Text", "v": "MJ001" })
    );
    assert_eq!(
        res["forms"][0]["controls"]["Out1"]["font_name"],
        "IPAmjMincho"
    );

    // 2. Run pure hex coercion UDF with args.
    let udf_res = sess
        .run_access_macro_json(&json!({
            "proc_name": "SearchMod.SurrogateHex",
            "args": [{ "t": "Text", "v": "2000B" }]
        }))
        .expect("run SurrogateHex");
    assert_eq!(udf_res["value_text"], "D840DC0B");

    // 3. Run Form_* event handler with implicit active_form + previous_control -> Clipboard + DoCmd.
    let form_res = sess
        .run_access_macro_json(&json!({
            "proc_name": "Form_Card.CopyBtn_Click",
            "forms": [{
                "name": "Card",
                "controls": {
                    "GlyphBox": { "name": "GlyphBox", "value": { "t": "Text", "v": "葛\u{E0100}" } }
                }
            }],
            "previous_control": "GlyphBox"
        }))
        .expect("run Form_Card.CopyBtn_Click");
    assert_eq!(form_res["clipboard_text"], "葛\u{E0100}");
    assert_eq!(form_res["actions"][1]["action"], "RunMacro");
    assert_eq!(form_res["actions"][1]["args"][0], "AfterCopy");

    // 4. Verify fail-closed read-only SQL sandbox across the DLL boundary.
    let err = sess
        .run_access_macro_json(&json!({
            "proc_name": "SearchMod.TryDelete",
            "seed_sql": ["CREATE TABLE chars (code TEXT)"],
            "read_only": true
        }))
        .expect_err("read-only must block DoCmd.RunSQL DELETE");
    assert!(
        matches!(err, VbaCallError::Runtime { number: 70, .. }),
        "expected VBA Permission Denied (70), got {err:?}"
    );
}

#[test]
fn desktop_owned_vba_session_executes_access_macro() {
    let rt = vba_loader::load_from_path(&vba_dll::path()).expect("load ibis_vba DLL");
    let mut owned = OwnedVbaSession::from_owned(rt).expect("create OwnedVbaSession");
    owned
        .load_modules_json(&json!({
            "modules": [{
                "name": "OwnedMod",
                "kind": "standard",
                "source": "Option Compare Database\nPublic Function Ping() As String\n    Ping = \"access-ok\"\nEnd Function\n"
            }]
        }))
        .expect("load module");
    let res = owned
        .run_access_macro_json(&json!({ "proc_name": "OwnedMod.Ping" }))
        .expect("run OwnedMod.Ping");
    assert_eq!(res["value_text"], "access-ok");
}
