{
  lib,
  rustPlatform,
  pkg-config,
  wrapGAppsHook4,
  copyDesktopItems,
  makeDesktopItem,
  gtk4,
  adwaita-icon-theme,
  mupdf,
  sqlite,
}:
let
  manifest = lib.importTOML ./Cargo.toml;
in
rustPlatform.buildRustPackage {
  pname = manifest.package.name;
  inherit (manifest.package) version;

  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./build.rs
      ./src
    ];
  };
  cargoLock.lockFile = ./Cargo.lock;

  nativeBuildInputs = [ pkg-config wrapGAppsHook4 copyDesktopItems ];
  buildInputs = [ gtk4 mupdf sqlite ];

  # Used for icons that the user's own theme does not have.
  preFixup = ''
    gappsWrapperArgs+=(--suffix XDG_DATA_DIRS : "${adwaita-icon-theme}/share")
  '';

  desktopItems = [
    (makeDesktopItem {
      name = "local.bookmap.Desk";
      desktopName = "Book Map";
      comment = "PDF・画像・テキストを机に並べて読む";
      exec = "book-map --desk %F";
      icon = "accessories-dictionary";
      categories = [ "Office" "Viewer" ];
      keywords = [ "PDF" "Image" "Text" "Reading" "読書" "机" "画像" "テキスト" ];
      startupWMClass = "local.bookmap.Desk";
    })
  ];

  meta = {
    description = "Desk for reading PDFs, images and text side by side";
    mainProgram = "book-map";
    platforms = [ "x86_64-linux" ];
  };
}
