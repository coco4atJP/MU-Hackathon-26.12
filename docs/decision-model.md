# オプトインのディシジョンモデル

Issue一覧の取得時に、OpenAI互換のHTTPエンドポイントを使って
**難易度・脅威度・重要度の助言**を出します。通常の収集、受信箱の同期、
ダッシュボード、常駐ユニットには追加のモデル呼び出しがありません。
実際のキュー状態、マージ、監査等級、承認、リリースは変更しません。

```sh
cargo build --locked
target/debug/factory --db /path/to/factory.sqlite3 issues \
  --decision-worker "$PWD/workers/issue_decision_model.py" \
  --decision-config /path/to/operator/model.json \
  --decision-signal-map "$PWD/fixtures/decision-signals.toml" \
  --decision-limit 3
```

接続設定は [HTTPモデルの設定](factory-execution.md#モデルを切り替えて接続する) と同じ
`{"url":"http://127.0.0.1:18091/v1/chat/completions","model":"local"}` です。
認証が必要なら運用者が権限0600の別ファイルを用意し、設定に `key_file` を置きます。
接続先のデータ処理・費用を確認してから外部HTTPSを設定してください。
HTTPはIPアドレスのループバックのみ、プロキシやリダイレクトは使いません。

製品に合わせ、運用者が `[[signal]]` の `area` と `code` に既知の組み合わせを登録し、
`symptom` を `request-timeout`、`save-failed`、`navigation-failed`、
`visual-mismatch`、`slow-response` から選びます。
送信されるのはこの固定語彙と件数区分（1件は `single`、2〜9件は
`several`、10件以上は `many`）のみです。未マップの項目・操作シグナルは送らず、
元の `area`・`code`・報告文・イベントID・画面や音声は渡しません。

SQLiteから一覧を読み終えてから、先頭の対象Issueを最大4件まで逐次処理します。
応答の型不正、ツール呼び出し、通信エラー、タイムアウトでは `Unknown` に戻します。
`advisory.suggested_queue` は閲覧時の参考で、永続化せず `state` も書き換えません。
根拠が増えた時の再分類や自動トリアージはまだ常駐経路に接続していません。

Rustの `JsonDecisionPort::decide<Input, Output>` は役割別の型付きJSONに再利用できます。
専用の入出力と未知時の扱いを用途ごとに定義し、承認や実行権限を応答に持たせないでください。
