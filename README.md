# memex-nix

Home Manager で Obsidian と Vault を用意します。日誌、テンプレート、タスク一覧を含む骨格は `skeleton/` にあります。

## 新しい Vault を作る

flake の inputs に `memex-nix.url = "github:khimoo/memex-nix";` を追加し、Home Manager の modules に `inputs.memex-nix.homeModules.default` を加えます。ホーム設定に次を書きます。

```nix
{
  services.memex = {
    enable = true;
    initializeVault = true;
    obsidian.enable = true;
  };
}
```

Home Manager の設定を適用し、Obsidian で `~/memex` を開きます。プラグインの内容を確認して有効化し、`Home.md` を開きます。

## 骨格をリンクで配る

`services.memex.skeletonLinkSource` に骨格ディレクトリの絶対パスを指定します。配布された骨格と同じ相対パスにある静的ファイルをリンクします。既存ファイルは保持します。既存の Vault でも利用できます。新規作成時は `.obsidian/` と Git 用のファイルをコピーします。

## 資料を同期する

資料を Google Drive に保存する場合は、rclone の remote を設定し、`services.memex.sync.enable = true` を追加します。設定を適用して `memex-setup` を実行します。`rcloneRemote` の既定値は `gdrive` です。`sync.autoSync = true` で commit・pull 後と定期的に同期できます。手動で実行する場合は `memex-sync` を使います。同期するファイルの種類は Vault の `.gitattributes` の `annex.largefiles` で指定します。
