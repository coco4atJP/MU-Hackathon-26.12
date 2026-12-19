# 用語集（Swarm ボード）

`swarm_board` テーブル（`src/schema.sql`）と `src/board.rs`・ダッシュボード（`src/http/dashboard.rs` / `src/http/dashboard.js`）で使われる主要用語の定義です。

| 用語 | 型・制約 | コードでの使われ方 |
| --- | --- | --- |
| `run` | `TEXT`（`board::atom` 準拠: 1〜96文字、先頭英数字、残りは英数字・`.`・`_`・`-`） | 1回の実行単位を識別する Run ID。`swarm-import` では `--run` 指定値または入力ファイルの親ディレクトリ名（`board::run_id`）、`swarm-plan` では `plan-<uuid>` を使う。`UNIQUE(run, origin, position)` の一部で、処理レポートは最後に記録された `seq` の `run` を集計対象にする。 |
| `event` | `TEXT`（固定12種） | ボード上の出来事を表す種別。`board::publish` が受理するのは `run_start` / `plan` / `preflight` / `lane_start` / `lane_retry` / `lane_handoff` / `lane_done` / `verify_start` / `verdict` / `fix_round` / `merged` / `run_end` のみで、それ以外のイベント名は取り込み時に無視される。処理レポートでは初回出現順（`ORDER BY MIN(seq)`）で件数を集計する。 |
| `details` | `TEXT`（JSON オブジェクト文字列） | `board::publish` の許可リストを通った補助属性だけを格納する列。保持対象は `atom` 文字列（`lane` / `harness` / `model` / `from` / `to` / `source` / `status` / `seat` / `verdict` / `role`）、数値 `0.0..=1e12`（`chars` / `elapsed_s` / `files` / `round`）、真偽値（`ok` / `merged`）、`lanes`（`atom` 文字列の配列、最大30件）。`prompt` や `learned_rule` などの自由文は保存しない。`board::read` で各イベントオブジェクトへ展開して返す一方、処理レポート（`last_imported_run_report`）は `details` を読まず件数と時刻のみを集計する。 |
| `verdict` | イベント名または `details` 内の `atom` 文字列 | コード上では2箇所で使われる。(1) 検証結果のイベント種別としての `event = "verdict"`、(2) `details` 内の `verdict` フィールド（例: `"passed"`, `"failed"`）。ダッシュボードのイベント一覧やティッカー表示では、イベントに `verdict` があれば優先してバッジ表示し、無い場合は `status` にフォールバックする。 |

## 参照元ファイル

- [`src/schema.sql`](../src/schema.sql) — `swarm_board` テーブル定義
- [`src/board.rs`](../src/board.rs) — `atom` / `publish` / `import` / `read` / `last_imported_run_report`
- [`src/http/dashboard.rs`](../src/http/dashboard.rs)・[`src/http/dashboard.js`](../src/http/dashboard.js) — 処理レポートと `verdict` バッジ描画
