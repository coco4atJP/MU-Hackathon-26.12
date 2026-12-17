# 発表デモの操作順

発表時に「ダッシュボード起動 → PRを投げる → 処理レポート確認」の流れを最小手順で見せるための操作メモです。すべてのコマンドは同じ作業ディレクトリ（または同じ `--db`）で実行します。

## 1. ダッシュボードを起動する

別々のターミナルで常駐巡回（`serve`）と読み取り専用ダッシュボード（`dashboard`）を起動します。

```sh
mkdir -p local-runs
cargo run --locked -- serve --runs local-runs
```

```sh
cargo run --locked -- dashboard
```

ブラウザで [http://127.0.0.1:8787/](http://127.0.0.1:8787/) を開き、初期状態の「処理レポート」を確認します。

## 2. PRを投げて実行ログを取り込む

独立ブランチで小さな変更を作成し、`main` 向けに PR を作成します。

```sh
git checkout -b docs/sample-demo origin/main
# 変更・確認・コミット後に push
git push -u origin docs/sample-demo
gh pr create --base main
```

PR に対する Swarm / Harness の実行ログ（`board.jsonl`）が `local-runs/<run-id>/board.jsonl` に出力されると、常駐中の `serve` が自動で SQLite に取り込みます。手動で取り込む場合は次を実行します。

```sh
cargo run --locked -- swarm-import local-runs/<run-id>/board.jsonl
```

## 3. 処理レポートを確認する

[http://127.0.0.1:8787/](http://127.0.0.1:8787/) に戻り、「処理レポート（最後に取り込んだ Run）」が更新されていることを確認します。

- **Run ID**: 最後に取り込んだ実行の識別子
- **開始・初回記録**: `run_start`（無ければ初回イベント）の時刻
- **イベント総数**: 対象 Run で取り込まれた件数
- **最後に取り込んだイベント**: 最新のイベント名と時刻
- **イベント別件数**: 初回出現順のイベント別カウント

ダッシュボードは自動ポーリングで更新されるため、ページ全体を再読み込みせずに反映を確認できます。

## 関連ドキュメント

- [README](../README.md) — 全体の起動手順とコマンド概要
- [オフラインデモと検証範囲](closed-loop-demo.md) — 自己改善サイクルのローカルデモ
- [掲示板から仕事を取る](board.md) — `cycle` の掲示板運用とローカルダッシュボード表示
