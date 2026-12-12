use serde_json::Value;
use std::{path::Path, process::Command};

#[test]
fn disagreements_come_first_and_locations_align_by_suffix_and_nearby_lines() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/consensus");
    // consensus reads local sycophancy rates; never let it see a real state directory.
    let state = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_multi-ai"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", state.path())
        .env("MULTI_AI_STATE_DIR", state.path())
        .arg("consensus")
        .args(["grok.md", "kimi.md", "codex.md"].map(|f| fixtures.join(f)))
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = report["rows"].as_array().unwrap();
    let kinds: Vec<_> = rows.iter().map(|r| r["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["结论相反", "仅一家", "全部提到"]);
    assert_eq!(rows[0]["verdicts"]["grok"], true);
    assert_eq!(rows[0]["verdicts"]["kimi"], false);
    assert_eq!(rows[2]["seats"].as_array().unwrap().len(), 3);
    let unaligned = report["unaligned"].as_array().unwrap();
    assert!(
        unaligned
            .iter()
            .any(|u| u["seat"] == "codex" && u["summary"].as_str().unwrap().contains("隐患"))
    );
    assert!(
        !unaligned
            .iter()
            .any(|u| u["summary"].as_str().unwrap().contains("结尾说明"))
    );
    let one = Command::new(env!("CARGO_BIN_EXE_multi-ai"))
        .env_clear()
        .env("HOME", state.path())
        .env("MULTI_AI_STATE_DIR", state.path())
        .arg("consensus")
        .arg(fixtures.join("grok.md"))
        .output()
        .unwrap();
    assert!(!one.status.success());
}

fn compare(left: &str, right: &str) -> Value {
    let root = tempfile::tempdir().unwrap();
    for (name, body) in [("left.md", left), ("right.md", right)] {
        std::fs::write(root.path().join(name), body).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_multi-ai"))
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", "/usr/bin:/bin")
        .env("MULTI_AI_STATE_DIR", root.path())
        .current_dir(root.path())
        .args(["consensus", "left.md", "right.md", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn incidental_boolean_fenced_example_and_unresolved_claim_are_not_verdicts() {
    let index = compare(
        "src/a.rs:1 参数为 `enabled: false`，确认调用顺序。\n\n```md\nsrc/b.rs:2 CONFIRMED\n```\n\n| src/c.rs:3 | UNCLEAR | 输出 true |\n| src/d.rs:4 | 待定 | 描述中的误报 |",
        "src/a.rs:1 传入 true。\n\n| src/b.rs:2 | 未确认 |\n| src/c.rs:3 | 存疑 |\n| src/d.rs:4 | 未确认 |",
    );
    assert_eq!(index["pending_verification"], serde_json::json!([]));
    let rows = index["rows"].as_array().unwrap();
    assert!(rows.len() >= 4);
    for row in rows {
        assert!(
            row["verdicts"]
                .as_object()
                .unwrap()
                .values()
                .all(Value::is_null),
            "{row}"
        );
    }
}

#[test]
fn independent_statements_and_self_contradictions_are_not_overwritten() {
    let index = compare(
        "## CONFIRMED src/a.rs:12 用户切换后保留旧缓存\n\n| src/b.rs:5 | CONFIRMED | lock leak |\n| src/b.rs:5 | REFUTED | lock leak |",
        "## REFUTED src/a.rs:12 价格排序错误",
    );
    let rows = index["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "{index}");
    assert_eq!(index["pending_verification"], serde_json::json!([]));
    for expected in [true, false] {
        assert!(
            rows.iter()
                .any(|row| row["location"] == "src/b.rs:5" && row["verdicts"]["left"] == expected)
        );
    }
}

#[test]
fn verdict_column_beats_incidental_text_and_keeps_genuine_disagreement() {
    let index = compare(
        "| 位置 | 判定 | 证据 |\n| src/a.rs:10 | CONFIRMED | cache invalidation 回归，曾判误报 |\n| src/b.rs:5 | 确认 | 重复写入 |",
        "| a.rs:13 | REFUTED | cache invalidation |\n| src/b.rs:5 | 误报 | 重复写入 |",
    );
    assert_eq!(
        index["pending_verification"].as_array().unwrap().len(),
        2,
        "{index}"
    );
}

#[test]
fn structured_claims_are_distinct_even_if_one_is_a_prefix() {
    let index = compare(
        "## CONFIRMED src/a.rs:1\nClaim: total > 1\n\n## CONFIRMED src/b.rs:7\n主张：已有权限校验\n\n## REFUTED src/c.rs:5 价格排序\n\n## CONFIRMED src/d.rs:5 缓存失效",
        "## REFUTED src/a.rs:1\nClaim: total > 10\n\n## REFUTED src/b.rs:7\n主张：空值遗漏\n\n## REFUTED src/c.rs:5 接口超时\n\n## REFUTED src/d.rs:5 已有权限校验",
    );
    assert_eq!(index["pending_verification"], serde_json::json!([]));
    assert_eq!(index["rows"].as_array().unwrap().len(), 8, "{index}");
}

#[test]
fn explicit_claim_operators_and_english_review_actions_are_not_lost() {
    let index = compare(
        "## CONFIRMED src/a.rs:2\nClaim: ready || paid\n\nWe confirmed the implementation calls src/b.rs:2.",
        "## REFUTED src/a.rs:2\nClaim: ready || pending\n\nThe parameter in src/b.rs:2 is false.",
    );
    assert_eq!(index["pending_verification"], serde_json::json!([]));
    for row in index["rows"].as_array().unwrap() {
        if row["location"] == "src/b.rs:2" {
            assert!(row["verdicts"]["left"].is_null());
        }
    }
}

#[test]
fn explicit_table_claims_are_independent_of_evidence_wording() {
    let index = compare(
        "| 位置 | 判定 | 命题 | 证据 |\n| src/a.rs:5 | 真问题 | 重入 | 路径 A |\n| src/b.rs:5 | 真问题 | 打开权限 | 点击 |",
        "| 位置 | 判定 | 命题 | 证据 |\n| src/a.rs:6 | 误报 | 重入 | 路径 B |\n| src/b.rs:5 | 误报 | 打开权限后超时 | 点击 |",
    );
    assert_eq!(index["rows"].as_array().unwrap().len(), 3, "{index}");
    assert_eq!(
        index["pending_verification"].as_array().unwrap().len(),
        1,
        "{index}"
    );
}
