# quaderno-sync

Linux で QUADERNO の `Document/` 全体と手元のフォルダの PDF を双方向に同期します。Reading、Book Map、クラウドは使いません。

## 手動で使う

端末を登録済みの PC で、端末と同じ LAN に接続します。端末を起こして編集中の文書を閉じます。

```sh
nix run . -- status
nix run . -- sync --directory "$HOME/QUADERNO"
```

`status` は端末の PDF 件数だけを確認します。初回の `sync` は PC だけにある PDF を端末へ送り、端末だけにある PDF を PC へ取り込みます。事前に両方のバックアップを取ってください。同じ場所に異なる内容があれば保留します。Bluetooth PAN で接続するときはペアリング後に `--bluetooth` を付けます。

**現在は1台の PC と1台の端末用です。** Reading の端末同期を止めてから使います。端末上の排他には既存の `Reading.sync.lock` を共用します。別の PC や Reading の同期記録の引き継ぎには対応していません。

## 資料の扱い

- 同期フォルダに PDF を置くか、外部の PDF へのシンボリックリンクを作ります。リンク先の内容も更新するので、自分で管理するフォルダを指定してください。隠しファイルと空フォルダは送りません。
- 端末上の改名や移動に合わせて同期フォルダ内のファイルやリンクを移します。リンク先の原本は改名しません。リンク切れや双方で異なる改名は保留します。
- 同時に手書きした場合は前回の PDF と双方の PDF を比較します。統合できない変更は保留します。
- 端末から消した場合、未編集ならリンクだけを外します。通常の PDF は同期記録の `removed/` に退避します。
- PC から外した場合、端末からの削除は保留します。`sync --allow-removals` で前回から端末側に変更のない削除候補すべてを削除します。
- 同期記録と基準 PDF は既定で `~/.local/state/quaderno-sync/` に保存します。`--state` で変更できます。同期中にファイルを編集しないでください。

## Home Manager

この flake の `homeModules.default` を import して設定します。手動同期を確認してから `autoSync` を有効にしてください。

```nix
services.quaderno-sync = {
  enable = true;
  directory = "${config.home.homeDirectory}/QUADERNO";
  autoSync = true;
  intervalSeconds = 300;
};
```

自動同期はユーザーの systemd タイマーで行い、端末からの削除は実行しません。
