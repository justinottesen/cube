{ pkgs ? import <nixpkgs> { } }:
let
  # Loaded at run time by the windowing and graphics libraries, which NixOS
  # does not put anywhere they would be found by default.
  runtimeLibs = with pkgs; [
    wayland
    libxkbcommon
    vulkan-loader
    libGL
    xorg.libX11
    xorg.libXcursor
    xorg.libXi
    xorg.libXrandr
  ];
in
pkgs.mkShell {
  # btleplug talks to BlueZ over D-Bus, which needs libdbus at build time.
  nativeBuildInputs = [ pkgs.pkg-config ];
  buildInputs = [ pkgs.dbus ];
  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath runtimeLibs;
}
