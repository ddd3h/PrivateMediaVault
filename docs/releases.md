# macOS の自動更新とリリース

Apple Silicon / macOS 12 以降に対応。Sparkle 2.10.1 が起動時と1時間ごとに
更新を確認し、署名を検証してダウンロードする。通常はアプリ終了時に適用する。
更新確認に失敗してもライブラリは利用できる。メニュー「アップデートを確認…」で
手動確認でき、設定の「アップデート」で自動更新を無効にできる。
取り込み・移行中に更新の再起動が要求された場合は、処理完了まで延期する。

通信先は GitHub Releases の更新フィードと配布ファイルのみ。システムプロファイルの
送信は無効。メディア、パスワード、検索語、ライブラリの場所は送信しない。
開発用の `cargo run` では更新を開始しない。

## 初回設定（macOS、リポジトリ管理者）

```bash
bash scripts/download-sparkle.sh
target/sparkle/bin/generate_keys --account private-media-vault
```

表示された公開鍵を GitHub リポジトリの Settings → Secrets and variables →
Actions → Variables に `SPARKLE_PUBLIC_ED_KEY` として登録する。
秘密鍵をエクスポートし、Actions の Secret `SPARKLE_PRIVATE_KEY` に登録する。

```bash
umask 077
target/sparkle/bin/generate_keys --account private-media-vault -x /tmp/pmv-sparkle-private.key
gh secret set SPARKLE_PRIVATE_KEY --repo ddd3h/PrivateMediaVault < /tmp/pmv-sparkle-private.key
```

登録後、エクスポートした一時ファイルを削除し、Keychain の鍵を安全にバックアップする。
鍵はリリース間で維持する。秘密鍵をリポジトリや配布物に含めない。
ワークフローは公開鍵と秘密鍵の一致も検証する。

## リリース

1. `Cargo.toml` の workspace version を上げ、`cargo check -p vault-core` で
   `Cargo.lock` に反映する。`v0.2.1` のように一致するタグを作る。
2. 変更とタグを GitHub に反映して、タグを対象に正式リリースを公開する。
3. `macOS release` Actions がテスト、ビルド、アプリのパッケージ、更新署名を実行し、
   DMG・ZIP・署名済み `appcast.xml` をそのリリースに添付する。

更新先は GitHub の Latest リリース。プレリリースは配信しない。
古いバージョンのリリースを Latest に指定しないこと。ZIP の公開後にフィードを公開するため、
フィードが未公開ファイルを参照することはない。

既存の v0.2.0 には更新機能がないので、更新対応版を一度だけ DMG から手動でインストールする。
以降は自動更新される。VLC は従来どおり `/Applications/VLC.app` に別途必要。
アプリの署名は従来と同じ ad-hoc 署名で、Apple の公証は行っていない。

## 検証

`python3 -m unittest discover -s scripts/tests` と `cargo test --workspace --locked` を実行する。
macOS では古い更新対応版と、新しい署名済み配布物を使って次も確認する。

- 自動確認・手動確認から新しいバージョンへ更新できること。
- 改変した ZIP やフィードを拒否すること。
- オフラインでもライブラリが開き、自動更新オフの設定が再起動後も維持されること。
- 取り込み・移行中は更新の再起動を待ち、完了後に再開できること。

仕様の参照: [Sparkle の設定](https://sparkle-project.org/documentation/customization/)、
[更新の配信](https://sparkle-project.org/documentation/publishing/)。
