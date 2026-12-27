{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  # btleplug talks to BlueZ over D-Bus, which needs libdbus at build time.
  nativeBuildInputs = [ pkgs.pkg-config ];
  buildInputs = [ pkgs.dbus ];
}
