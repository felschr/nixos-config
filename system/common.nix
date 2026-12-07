{ config, pkgs, ... }:

{
  imports = [
    ./boot.nix
    ./builds.nix
    ./zram.nix
    ./i18n.nix
    ./nix.nix
    ./nix-ld.nix
    ./networking.nix
    ./hardened.nix
  ];

  environment.variables.EDITOR = "hx";

  environment.systemPackages = with pkgs; [
    wget
    curl
    openssl
    rage
    neovim
    unstable.helix
  ];
}
