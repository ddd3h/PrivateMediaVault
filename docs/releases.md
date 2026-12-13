# macOS の自動更新とリリース

Apple Silicon / macOS 12 以降に対応。Sparkle 2.10.1 が起動時と1時間ごとに
更新を確認し、署名を検証してダウンロードする。通常はアプリ終了時に適用する。
更新確認に失敗してもライブラリは利用できる。メニュー「アップデートを確認…」で
手動確認でき、設定の「アップデート」で自動更新を無効にできる。
取り込み・移行中に更新の再起動が要求された場合は、処理完了まで延期する。

通信先は GitHub Releases の更新フィードと配布ファイルのみ（libVLC アーカイブは同意後にのみ取得）。システムプロファイルの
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
以降は自動更新される。VLC.app は任意。アプリが libVLC をダウンロードできるため、なくても動画を再生できる。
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

## libVLC の配布

動画再生には libVLC が必要。アプリは `/Applications/VLC.app` があればそれを使い、
なければ libVLC のダウンロードを提案する。ダウンロードはユーザーが同意した場合
（動画を VLC なしで開いたとき、または設定から）だけ行い、`libvlc-<version>` の
プレリリースから取得する。`crates/vault-player/src/install.rs` に固定した SHA-256 で
検証し、`~/Library/Application Support/private-media-vault/libvlc/<version>/` に
インストールする。`/Applications/VLC.app` が存在すれば従来どおりそちらも使える。

VLC 公式の arm64 DMG を改変せずに再配布する。ライセンスは GPLv2+ / LGPLv2.1+。
ライセンス本文はアーカイブ内の `licenses/` にあり、対応するソース（VLC のソース tarball）は
同じリリースに添付する。

### 新しい libVLC バージョンを配布する手順

1. `scripts/package-libvlc.py` の `VLC_RELEASES` に版と、VideoLAN の `.sha256` ファイルの
   2 つの SHA-256 値を追加する。
2. タグ `libvlc-<version>` を push する。例: `git tag libvlc-3.0.24 && git push origin libvlc-3.0.24`
3. `libVLC package` ワークフローが、アーカイブ、VLC のソース tarball、NOTES を添付した
   プレリリースを作る。プレリリースは Latest にしない。
4. リリースノートの `RELEASE` スニペットを `crates/vault-player/src/install.rs` に貼る。
5. 通常どおりアプリをリリースする。
