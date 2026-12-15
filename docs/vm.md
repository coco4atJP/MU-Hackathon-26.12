# 専用VMで運用する

目標はチャットやブラウザを閉じても回る Factory。エージェントの共有ボードと、人が見るダッシュボードは別の入口です。ダッシュボードを止めても常駐処理には影響しません。

| 役割 | 現在の実装 |
| --- | --- |
| Factory 常駐 | ローカル Harness の `runs/<run-id>/board.jsonl` を監視し、変更分を冪等に取り込み。現在の実装は変更検知時にそのファイルの先頭から再読込 |
| ローカル Issue 化 | `collect` で入った構造化フィードバックを定期分類。操作の詰まりは要調査、反復する症状は分類待ち。GitHubへの発行はまだしない |
| Dreaming | サービス設定で1時間ごとに既存の合成プローブ3件。最終実行時刻と指摘の重複排除はDBに保存。新しい仮説の生成・モデル呼び出しはしない |
| 人向け画面 | 独立した読み取り専用プロセス。稼働時刻・Dreaming・直近25イベント。詳細はループバックのみ。任意でLANに集計表示。どちらも書き込み・実行操作なし |
| Swarm 実働 | 外部で起動した Harness は取り込み可。自動 dispatch・有料呼び出し・PR・マージ・リリースはまだ無効 |

## Linux / systemd

Rust stable（edition 2024）。事前に `cargo build --release --locked` でビルドします。管理者は作成済みの専用Linux VMで、信頼できるコミットをチェックアウトして実行します。初回はサービス専用のログイン不可ユーザーを作成します。ソースやリポジトリの認証はサービスに渡しません。

```sh
# Debian / Ubuntu の初回のみ。既存ユーザー・グループは再作成しない。
sudo groupadd --system software-factory
sudo useradd --system -g software-factory -M -s /usr/sbin/nologin software-factory
sudo useradd --system -g software-factory -M -s /usr/sbin/nologin software-factory-view

sudo install -d -o software-factory -g software-factory -m 0750 /var/lib/software-rsi-factory
sudo install -d -o software-factory -g software-factory -m 0750 /var/lib/software-rsi-factory/runs
sudo install -D -m 0755 target/release/factory /opt/software-rsi-factory/factory
sudo install -m 0644 deploy/factory.service deploy/factory-dashboard.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now factory.service factory-dashboard.service
sudo journalctl -u factory.service -u factory-dashboard.service -n 50
```

外部 Harness の `SWARM_RUNS_DIR` とログの読み取り権限をこの配置に合わせる。信頼できる同一ホストのログだけを対象にし、実行者のホームや認証情報はサービスと共有しない。複数の常駐プロセスを同じDBに対して起動しない。Harness 生ログには指示等が残り得るので、公開やダッシュボードへの直結はしない。

標準の詳細ダッシュボードは `127.0.0.1:8787`。別端末から読むには `ssh -N -L 8787:127.0.0.1:8787 <vm-host>` を使い、`http://127.0.0.1:8787/` を開きます。通常設定（2秒ごとに巡回）では最終稼働から30秒を超えると「更新停止の可能性」を表示します。

### LAN共有（任意、集計のみ）

LAN内の別端末から、VMのプライベートIPv4に直接アクセスします。例はVMが `192.168.1.40`、閲覧端末が `192.168.1.0/24` の場合です。実際の値に置き換え、VMのIPはDHCP予約等で固定してください。

1. VMと閲覧端末の間で通信できることを確認します。ローカルのVMなら、既存ネットワーク設定に合わせてブリッジや閲覧端末から到達可能なプライベートネットワークを使います。
2. VMのファイアウォールで、指定した信頼済みサブネットからVMのLAN IPのTCP 8787宛だけ許可します。ルーターの外向きポート転送、公開プロキシ、インターネット公開は設定しません。
3. 下記の設定を配置して、この追加サービスだけを有効にします。IPv4のプライベートアドレスにのみバインドし、実際の接続元が指定CIDR内にあるかも確認します。

```sh
sudo install -d -m 0755 /etc/software-rsi-factory
sudo tee /etc/software-rsi-factory/lan.env >/dev/null <<'CONFIG'
FACTORY_LAN_IP=192.168.1.40
FACTORY_LAN_CIDR=192.168.1.0/24
CONFIG
sudo install -m 0644 deploy/factory-dashboard-lan.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now factory-dashboard-lan.service
```

別のLAN端末で `http://192.168.1.40:8787/` を開きます。LAN画面と `/api/status` は集計のみ。報告の内容、証拠ID、窓口名、ボードの詳細は返しません。RSIの合成リプレイは起動時に独立した一時DBで実行され、実運用を変更しません。LAN版自体には利用者認証・TLSがないため、共有Wi-Fi等では使わずSSHの方式を使ってください。集計ビューだけ止めるには `sudo systemctl disable --now factory-dashboard-lan.service`。詳細画面とFactoryは従来通り動きます。

Tailscale経由で閲覧する場合は、Tailscaleアドレス（`100.64.0.0/10`）と同じ範囲のCIDRを指定します。Tailscaleの認証が境界になるので、閲覧できる端末はテイルネットのメンバーに限られます。

```sh
FACTORY_LAN_IP=100.121.153.76
FACTORY_LAN_CIDR=100.64.0.0/10
```

観測だけ止める場合は `sudo systemctl stop factory-dashboard.service`。Factory を止める場合は `sudo systemctl stop factory.service`（VM再起動後も無効にするなら `disable --now`）。この停止は別途起動された Harness 実行には伝播しない。DBのバックアップは稼働中に単純コピーせず、SQLiteのオンラインバックアップを使うかFactoryを止めて行う。生ログの保存期間とVMのディスク上限は運用側で決める。

## フィードバックの入口

送信元は自社の許可された収集器に限定する。操作はユーザーが許可した記号イベント（失敗や操作の詰まり）だけ、レビューは確認済み・構造化された所見だけ。本文・生の操作軌跡・入力値は送らない。たとえば同じ症状について独立したイベントIDが2つ届くとローカル Issue にまとまる。自動収集器や GitHub Webhook は未接続。

```sh
printf '%s\n' \
  '{"event_id":"review-242-1","source":"review","area":"editor","code":"save-retry"}' \
  '{"event_id":"smoke-589-1","source":"runtime","area":"editor","code":"save-retry"}' |
  sudo -u software-factory /opt/software-rsi-factory/factory --db /var/lib/software-rsi-factory/factory-rust.sqlite3 collect
```

## 実働を載せる境界

常時回すのは監視・キューで、エージェントは仕事があるときに並列起動する。次に入れる実行キューでは、用途ごとの同時実行数、日次予算、ジョブ期限、再起動に耐えるリースを別々に設定する。通常開発が空いたらDreamingに低優先度枠を渡し、提案は通常の検証を経て採用する。runnerを有効化する際は同じプロセスのネットワーク制限を外すのではなく、別の権限・認証・隔離を持つ worker として起動する。自動採用の評価基準や予算上限を、変更候補自身が書き換えられるようにしない。


## 配置後の確認

- `systemctl is-enabled factory.service factory-dashboard.service` がどちらも `enabled`、`systemctl is-active factory.service factory-dashboard.service` が `active`。
- 30秒以内の稼働時刻が出る。許可した別端末からLAN版を開ける場合は、個別報告や証拠IDが表示されないことを確認する。
- Factoryを再起動しても件数と分類ルールが残ることを確認する。GitHubのマージだけではVMへの更新は走らない。更新時は新バイナリをビルドしてサービスを止め、バイナリを置換し、使っているサービスを再起動する。

## サンプル製品の実行・配布を常駐させる（任意）

通常の観測サービスとは別の unit / DB で実行します。上にある初回ユーザー作成と Factory バイナリ配置の後、信頼できる同じ版の同梱ファイルを置きます。Python 3 と Git が必要です。

```sh
sudo install -D -m 0755 workers/basket_solver.py /opt/software-rsi-factory/workers/basket_solver.py
sudo install -m 0644 deploy/factory-pilot.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now factory-pilot.service
sudo -u software-factory /opt/software-rsi-factory/factory \
  --db /var/lib/software-rsi-factory-pilot/pilot.sqlite3 pilot-report
sudo journalctl -u factory-pilot.service -n 30
```

通常は次の6時間枠の終了後に、専用 state ディレクトリ内の `staging/` に検証用ファイルが1件出ます。状態は journal で見えます。通常の観測ダッシュボードには混ぜません。unit はループバックを含むホストのネットワーク/モデルサーバーに接続せず、ソルバーで確認します。停止は `sudo systemctl disable --now factory-pilot.service`。実行コマンドと Factory 自体の配布は [実行・監査・リリース](factory-execution.md) を参照してください。
