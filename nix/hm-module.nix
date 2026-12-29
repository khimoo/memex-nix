{ config, lib, pkgs, ... }:

let
  cfg = config.services.memex;

  validRemotePath = path: path != "" && !(lib.hasPrefix "/" path)
    && !(lib.hasInfix ":" path) && !(lib.hasInfix "\\" path)
    && !(builtins.elem ".." (lib.splitString "/" path));

  cli = import ./cli.nix {
    inherit pkgs;
    inherit (cfg) vaultDir rcloneRemote skeletonLinkSource excludePaths;
    inherit (cfg.sync) annexRemote folder;
    syncEnabled = cfg.sync.enable;
    obsidian = cfg.obsidian.enable;
  };

  mkSyncJob = import ./sync-job.nix {
    inherit lib pkgs cli;
    inherit (config.home) homeDirectory;
    inherit (cfg) after wants;
  };

  # vault フォルダ自体を用意する(initializeVault のときだけ activation が呼ぶ)。
  initVault = import ./init-vault.nix { inherit pkgs; };

  # vault へ骨格(分類フォルダ・運用ドキュメント・.obsidian)を非破壊コピーする。
  seedVault = import ./seed-vault.nix {
    inherit pkgs;
    skeleton = import ./skeleton.nix { inherit pkgs; };
  };

  obsidianPackage = import ./obsidian.nix {
    syncEnabled = cfg.sync.enable;
    pkgs = import pkgs.path {
      inherit (pkgs.stdenv.hostPlatform) system;
      config.allowUnfreePredicate = pkg: builtins.elem (lib.getName pkg) [ "obsidian" "obsidian-memex" ];
    };
  };
in
{
  options.services.memex = {
    enable = lib.mkEnableOption "memex(Obsidian vault)の完結型ワークフロー";

    vaultDir = lib.mkOption {
      type = lib.types.str;
      default = "${config.home.homeDirectory}/memex";
      example = "/home/alice/memex";
      description = ''
        vault(Obsidian のノートを置くフォルダ)の絶対パス。
        Drive に置くファイルは vault の .gitattributes(annex.largefiles)で決まる。
      '';
    };

    package = lib.mkOption {
      type = lib.types.package;
      readOnly = true;
      default = cli;
      description = "この Vault の設定を反映した memex コマンド。";
    };

    excludePaths = lib.mkOption {
      type = lib.types.listOf (lib.types.strMatching "[.]?[a-zA-Z0-9_][a-zA-Z0-9._-]*");
      default = [ ];
      description = "Git とローカル退避の対象から外す Vault 直下のディレクトリ名。";
    };

    initializeVault = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        vault フォルダを用意する(作成・git init・.gitignore の生成)。無ければ作るだけで、
        既にあるものは触らない。骨格の自動配置もこのオプションが有効なときだけ行う。

        既定は無効で、vault の存在は利用側の責務。ゼロから始める環境(配布先)だけ有効にする。
        既に別の経路で vault を用意している環境——ノートの private repo を clone する等——で
        有効にすると、clone より先に空のフォルダを作ってしまい clone を妨げる。
      '';
    };

    rcloneRemote = lib.mkOption {
      type = lib.types.str;
      default = "gdrive";
      description = ''
        同期先の rclone remote 名(`rclone config` で各自が作ったもの)。
        認証情報はこのモジュールの管轄外で、~/.config/rclone/rclone.conf に置かれる。
      '';
    };

    after = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      example = [ "network-online.target" ];
      description = "同期サービスの After。起動順序の依存を利用側から注入する穴。";
    };

    wants = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      example = [ "network-online.target" ];
      description = "同期サービスの Wants。";
    };

    sync = {
      enable = lib.mkEnableOption "git-annex による vault の資料の Drive 同期";
      autoSync = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = "memex setup で初期化した後に、commit・pull のたびと定期実行で同期する。";
      };
      annexRemote = lib.mkOption {
        type = lib.types.strMatching "[A-Za-z0-9][A-Za-z0-9_-]*";
        default = "gdrive";
        description = "Drive を指す git-annex の special remote の名前。";
      };
      folder = lib.mkOption {
        type = lib.types.str;
        default = "memex-annex";
        description = "rclone remote 内で git-annex が中身を置くフォルダ(remote からの相対パス)。初回の登録時だけ使う。";
      };
      intervalSeconds = lib.mkOption {
        type = lib.types.ints.positive;
        default = 900;
        description = "定期同期の間隔(秒)。";
      };
    };

    obsidian = {
      enable = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = ''
          Obsidian 本体を入れ、vault に .obsidian 設定(Obsidian 設定 + community plugin 本体)を
          initializeVault が有効なときに配置する。vaultDir/.obsidian が無いときだけ store の baseline をコピーし、
          既存の live 設定は触らない(非破壊)。以降の Obsidian 上の変更は local のみ。
        '';
      };

      installPackage = lib.mkOption {
        type = lib.types.bool;
        default = cfg.obsidian.enable;
        defaultText = "obsidian.enable";
        description = ''
          Obsidian 本体(同期を有効にした場合のみ git-annex を含むラッパー)を home.packages に入れる。
          既に別の経路で Obsidian を入れている環境では false にして衝突を避ける。
        '';
      };

    };

    skeletonLinkSource = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "/.*");
      default = null;
      example = "/home/alice/memex-nix/skeleton";
      description = "静的な骨格ファイルのリンク元ディレクトリ。既存の Vault にも適用でき、既存ファイルは保持します。";
    };
  };

  config = lib.mkMerge [
    (lib.mkIf cfg.enable {
      home.packages = [ cli ];
      assertions = [
        {
          assertion = !(builtins.elem ".git" cfg.excludePaths);
          message = "services.memex.excludePaths に .git は指定できません。";
        }
        {
          assertion = lib.hasPrefix "/" cfg.vaultDir;
          message = "services.memex.vaultDir には絶対パスを指定してください: ${cfg.vaultDir}";
        }
        {
          assertion = !cfg.sync.enable || validRemotePath cfg.sync.folder;
          message = "sync.folder は remote 内の相対パスにしてください。";
        }
      ];
    })

    # vault の用意は他のどの副作用よりも先。linkGeneration の後に置くのは、副作用を持つ
    # activation を write boundary より後ろに置くという home-manager の規約に合わせるため。
    (lib.mkIf (cfg.enable && cfg.initializeVault) {
      home.activation.memexVault = lib.hm.dag.entryAfter [ "linkGeneration" ] ''
        $DRY_RUN_CMD ${lib.getExe initVault} ${lib.escapeShellArg cfg.vaultDir}
      '';
    })

    (lib.mkIf (cfg.enable && cfg.excludePaths != [ ]) {
      home.activation.memexExclude = lib.hm.dag.entryAfter
        ([ "linkGeneration" ] ++ lib.optional cfg.initializeVault "memexVault") ''
          if [ -d ${lib.escapeShellArg cfg.vaultDir}/.git ]; then
            $DRY_RUN_CMD ${lib.getExe cli} apply-excludes
          fi
        '';
    })

    # vault の Git 操作(Obsidian 外の git、エージェント)は git-annex の filter を呼ぶので PATH に要る。
    # 中身の取得(git annex get)は rclone を呼ぶ。
    (lib.mkIf (cfg.enable && cfg.sync.enable) {
      home.packages = [ pkgs.git-annex pkgs.rclone ];
    })

    (lib.mkIf (cfg.enable && cfg.sync.enable && cfg.sync.autoSync) (mkSyncJob {
      name = "memex-sync";
      description = "memex の資料の中身を git-annex で Google Drive と同期する";
      dir = cfg.vaultDir;
      # 中身を送れるのは commit 済みのファイルだけで、届いた所在から中身を取るのは pull の後。
      # commit・pull・checkout のたびに追記される HEAD の reflog を監視する。
      watchPaths = [ "${cfg.vaultDir}/.git/logs/HEAD" ];
      inherit (cfg.sync) intervalSeconds;
    }))

    (lib.mkIf (cfg.enable && (cfg.initializeVault || cfg.skeletonLinkSource != null)) {
      home.activation.${if cfg.initializeVault then "seedVault" else "linkMemexSkeleton"} = lib.hm.dag.entryAfter ([ "linkGeneration" ] ++ lib.optional cfg.initializeVault "memexVault") ''
        $DRY_RUN_CMD ${lib.getExe seedVault} ${lib.escapeShellArgs (
          lib.optional (cfg.obsidian.enable && cfg.initializeVault) "--obsidian"
          ++ lib.optionals (cfg.skeletonLinkSource != null) [ "--link-source" cfg.skeletonLinkSource ]
          ++ lib.optional (!cfg.initializeVault) "--links-only"
          ++ [ cfg.vaultDir ]
        )}
      '';
    })

    (lib.mkIf (cfg.enable && cfg.obsidian.installPackage) {
      home.packages = [ obsidianPackage ];
    })

  ];
}
