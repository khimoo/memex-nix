# memex-nix

Obsidian の Vault を作成し、ノートと添付ファイルを管理します。既定の保存先は `~/memex` です。

PDF を読んだり手書きを共有したりする場合は、[読書環境のツール](#読書環境のツール)を参照してください。旧 reading の後継ツールはこのリポジトリの `packages/` で開発しています。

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

## 読書環境のツール

`packages/` に3つのツールを収めています。使い方は各 README を参照してください。対応する環境は x86_64-linux です。

| パッケージ | 用途 |
|---|---|
| [book-map](packages/book-map/README.md) | PDF・画像・テキストを机に並べて読む |
| [library-sync](packages/library-sync/README.md) | 資料フォルダを2台の PC で共有し、バックアップする |
| [quaderno-sync](packages/quaderno-sync/README.md) | QUADERNO と PDF を同期する。`merge-ink` は手書きを統合する |

```sh
nix run github:khimoo/memex-nix#book-map
```

Book Map で作業フォルダを選び、PDF をドロップします。机に保存するのは配置と参照先で、PDF への手書きは `Desks/.bookmap/` に入ります。どちらも Git で共有します。共有したい原本は [library-sync の対象](packages/library-sync/README.md)に置き、端末で読みたい PDF だけを [QUADERNO にリンク](packages/quaderno-sync/README.md#既存の原本にリンクする)します。

各ディレクトリは単独の flake です。`packages/<名前>` で `nix build` と `nix flake check` を実行できます。各ツールの nixpkgs を更新したら、ルートでも `nix flake update <名前>` を実行します。

Home Manager では `homeModules.reading-desk` が library-sync と quaderno-sync をつなぎます。本棚と端末用フォルダは `services.reading-desk.root`（既定は `~/Reading`）の下に置きます。Vault に置くには、`homeModules.memex` と `homeModules.reading-in-memex` も読み込みます。

```nix
{
  imports = with inputs.memex-nix.homeModules; [ memex reading-desk reading-in-memex ];
  home.packages = [ inputs.memex-nix.packages.x86_64-linux.book-map ];
  services.memex.enable = true;
  services.reading-desk = {
    enable = true;
    inMemex = true;
  };
  services.library-sync = {
    node = "desktop";
    repository = "rclone:gdrive:Vault";
    passwordFile = "/home/me/.config/library-sync/password";
  };
}
```

`inMemex` では、Vault の `Library/`、`Desks/`、`attachments/` を一つの保存先と世代で同期・バックアップします。3つのフォルダと `Desks/.gitignore` が必要です。

- `Library/` と `attachments/` は、Git が追跡していない通常のファイルをすべて扱います。
- `Desks/` は、`Desks/.gitignore` の `*` で無視した PDF、PNG、JPEG、WebP、GIF、SVG、MP4、CSV を扱います。ほかの規則で無視したファイルとビルド先は対象外です。
- 隠しファイル、リンク、中にある別の Git リポジトリ、QUADERNO、Vault のほかの場所は対象外です。
- Git で判定できないとき、またはフォルダが一つでもないときは、変更せずに停止します。

同じ3つのフォルダを quaderno-sync の検索先（`services.quaderno-sync.linkRoots`）にも設定します。端末から新しく届いた文書の原本が Vault にあればリンクを作り、[原本を移動・改名したとき](packages/quaderno-sync/README.md#原本を移動改名したとき)は `QUADERNO/` のリンクを直します。

コマンドは `library-sync` で、パスは `Library/本.pdf` のように Vault から指定します。同期記録は Vault の隣の `.<Vault の名前>-sync/` に置かれます。以前の3つの保存先から移るときは、`repository` に新しい保存先を指定し、`collections` の `attachments` と `desks` を外してから、[初回の設定](packages/library-sync/README.md#初回の設定)を行います。以前の保存先は変更されません。

`reading-desk` は library-sync と quaderno-sync の Home Manager モジュールを含みます。それぞれを単独で使う場合は `homeModules.library-sync` と `homeModules.quaderno-sync` を読み込みます。

### Book Map の机を資料の移動に追従させる

Obsidian のプラグイン Book Map Links は、Obsidian で資料やフォルダを移動・改名したときに、[机の配置と、PDF への手書きが指す場所を直します](packages/book-map/README.md#obsidian-で資料を移動改名する)。新しく作る Vault には骨格と一緒に入ります。既存の Vault には次の手順で入れます。

```sh
vault=~/memex
skeleton=$(nix build --no-link --print-out-paths github:khimoo/memex-nix#vault-skeleton)
mkdir -p "$vault/.obsidian/plugins/book-map-links"
install -m 644 "$skeleton"/.obsidian/plugins/book-map-links/* "$vault/.obsidian/plugins/book-map-links/"
```

Obsidian を再起動し、設定の「コミュニティプラグイン」で Book Map Links を有効にします。更新するときも同じ手順で上書きします。

## 手元のコピーを保存する

Obsidian と同期処理が Vault を更新していないときに実行します。保存先と復元先には Vault の外の未使用のパスを指定します。

```sh
memex backup ~/memex-copy
memex restore ~/memex-copy ~/memex-recovered
```

Git 履歴、未コミットの編集、無視ファイル、手元にある添付ファイルを含む平文のコピーです。リンクはリンクのまま保存します。クラウドにしかない中身や外部リンクの参照先は含みません。復元先には元の Git と git-annex の設定も含まれるため、別の PC で同期を始めるときは clone と setup を使ってください。

## 別のツールが管理するフォルダ

`services.memex.excludePaths = [ "Books" ".Books-cache" ];` のように Vault 直下のディレクトリ名を指定すると、`memex backup` がそのディレクトリを省き、Home Manager 適用時と初期化・clone 時に Git のローカル除外規則を追加します。別の方法で clone した場合は `memex apply-excludes` を実行します。追跡済みのファイルがある場合は処理を止めます。設定を外しても誤って Git に追加されないよう、既存の `.git/info/exclude` の規則は削除しません。

## git-annex を使っている Vault の添付同期

以下は git-annex を選んだ場合の手順です。上の `inMemex` 構成では `attachments/` も library-sync が扱うため、この設定は不要です。

Home Manager では `services.memex.sync.enable = true;` を追加します。単体の CLI では最初から利用できます。

1. `memex setup` で rclone の接続と git-annex の保存先を設定します。既定は `gdrive:memex-annex` です。
2. `memex status` で手元の変更と git-annex の設定を確認します。ネットワークへの接続は確認しません。
3. `memex sync` で添付ファイルを同期します。対象は Vault の `.gitattributes` の `annex.largefiles` で指定します。ノート本文の commit、pull、push は Git または Obsidian で行います。

`services.memex.sync.autoSync = true;` を追加すると、Git の HEAD の変更時と定期的に同期します。既定の間隔は15分です。Linux では systemd のユーザーサービス、macOS では launchd を使います。
