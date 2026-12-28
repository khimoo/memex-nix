# memex-nix

Obsidian の Vault を作成し、ノートと添付ファイルを管理します。既定の保存先は `~/memex` です。

## コマンドだけで使う

```sh
nix run github:khimoo/memex-nix -- init
nix run github:khimoo/memex-nix -- status
```

新規作成する場合は `init`、既存の Vault を取得する場合は `clone URL` を使います。どちらも既存の保存先を上書きしません。新規作成時は [skeleton](skeleton/) の日誌、テンプレート、タスク一覧、Obsidian 設定を配置します。Obsidian で開き、プラグインを確認してから有効にしてください。

## Home Manager で使う

flake の inputs に `memex-nix.url = "github:khimoo/memex-nix";` を追加し、Home Manager に以下を設定します。

```nix
{
  imports = [ inputs.memex-nix.homeModules.default ];
  services.memex = {
    enable = true;
    initializeVault = true;
    obsidian.enable = true;
  };
}
```

適用すると `memex` と Obsidian が使えます。保存先は `services.memex.vaultDir` で指定します。既存の Vault を使う場合や `memex clone URL` で取得する場合は `initializeVault` を省きます。

骨格をリンクする場合は `skeletonLinkSource` に骨格ディレクトリの絶対パスを指定します。適用時に既存のファイルを残し、足りない静的ファイルだけをリンクします。新規作成時の `.obsidian/` と Git 用のファイルはコピーします。

## 添付ファイルの同期

Home Manager では `services.memex.sync.enable = true;` を追加します。単体の CLI では最初から利用できます。

1. `memex setup` で rclone の接続と git-annex の保存先を設定します。既定は `gdrive:memex-annex` です。
2. `memex status` で手元の変更と git-annex の設定を確認します。ネットワークへの接続は確認しません。
3. `memex sync` で添付ファイルを同期します。対象は Vault の `.gitattributes` の `annex.largefiles` で指定します。ノート本文の commit、pull、push は Git または Obsidian で行います。

`services.memex.sync.autoSync = true;` を追加すると、Git の HEAD の変更時と定期的に同期します。既定の間隔は15分です。Linux では systemd のユーザーサービス、macOS では launchd を使います。

## 手元のコピーを保存する

Obsidian と同期処理が Vault を更新していないときに実行します。保存先と復元先には Vault の外の未使用のパスを指定します。

```sh
memex backup ~/memex-copy
memex restore ~/memex-copy ~/memex-recovered
```

Git 履歴、未コミットの編集、無視ファイル、手元にある添付ファイルを含む平文のコピーです。リンクはリンクのまま保存します。クラウドにしかない中身や外部リンクの参照先は含みません。復元先には元の Git と git-annex の設定も含まれるため、別の PC で同期を始めるときは clone と setup を使ってください。

## 別のツールが管理するフォルダ

`services.memex.excludePaths = [ "Books" ".Books-cache" ];` のように Vault 直下のディレクトリ名を指定すると、`memex backup` がそのディレクトリを省き、Home Manager 適用時と初期化・clone 時に Git のローカル除外規則を追加します。別の方法で clone した場合は `memex apply-excludes` を実行します。追跡済みのファイルがある場合は処理を止めます。設定を外しても誤って Git に追加されないよう、既存の `.git/info/exclude` の規則は削除しません。
