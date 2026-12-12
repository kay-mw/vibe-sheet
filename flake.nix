{
  description = "vibe-sheet: a small, fast CSV editor";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
  };

  outputs =
    { self, nixpkgs, ... }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };

      # Libraries winit/glow dlopen() at runtime (window, GL, keyboard).
      runtimeLibs = with pkgs; [
        libGL
        fontconfig
        libxkbcommon
        wayland
        libx11
        libxcursor
        libxi
        libxrandr
      ];
      libPath = pkgs.lib.makeLibraryPath runtimeLibs;
    in
    {
      packages.${system}.default = pkgs.rustPlatform.buildRustPackage {
        pname = "vibe-sheet";
        version = "0.1.0";
        src = ./.;
        cargoLock.lockFile = ./Cargo.lock;
        nativeBuildInputs = [
          pkgs.makeWrapper
          pkgs.copyDesktopItems
        ];
        # share/applications/vibe-sheet.desktop, so app launchers (rofi, etc.) list it.
        desktopItems = [
          (pkgs.makeDesktopItem {
            name = "vibe-sheet";
            desktopName = "vibe-sheet";
            genericName = "Spreadsheet";
            comment = "A small, fast CSV editor";
            exec = "vibe-sheet %F";
            icon = "x-office-spreadsheet";
            categories = [
              "Office"
              "Spreadsheet"
            ];
            mimeTypes = [
              "text/csv"
              "text/tab-separated-values"
            ];
          })
        ];
        postInstall = ''
          wrapProgram $out/bin/vibe-sheet --prefix LD_LIBRARY_PATH : ${libPath}
        '';
      };

      devShells.${system}.default = pkgs.mkShell {
        packages = with pkgs; [
          rustc
          cargo
          clippy
          rustfmt
          rust-analyzer
        ];
        LD_LIBRARY_PATH = libPath;
      };
    };
}
