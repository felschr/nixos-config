{
  inputs,
  config,
  pkgs,
  lib,
  ...
}:

let
  inherit (inputs.self.outputs) nixConfig;
in
{
  nixpkgs.config.allowUnfree = true;

  nixpkgs.overlays = [
    (final: prev: {
      inherit (final.lixPackageSets.stable)
        nixpkgs-review
        # nix-direnv # HINT infinite recursion, overwritten in home-manager config instead
        nix-eval-jobs
        nix-fast-build
        colmena
        ;
    })
  ];

  nix = {
    package = pkgs.lixPackageSets.stable.lix;
    settings = {
      # mirrors NIX_CONFIG set in CI
      accept-flake-config = true;
      trusted-users = [ "@wheel" ];
      substituters = nixConfig.extra-substituters;
      trusted-public-keys = nixConfig.extra-trusted-public-keys;
      # keep desktops usable while a rebuild compiles in the background
      max-jobs = 1;
      cores = 12;
    };
    # both run alongside the 03:00 autoUpgrade (reboot window 03:00-05:00) and
    # hammer the same CPU/IO the upgrade build needs, so keep them apart
    optimise.dates = [ "Sat 05:30" ];
    gc = {
      automatic = true;
      dates = "Sun 05:00";
      options = "--delete-older-than 30d";
    };
  };

  system.autoUpgrade = {
    enable = true;
    dates = "03:00";
    flake = "/etc/nixos";
  };

  programs.git = {
    enable = true;
    config.safe.directory = [ "/etc/nixos" ];
  };

  systemd.services.nixos-upgrade.preStart =
    let
      inputsToIgnore = [
        "self"
      ];
      inputsToUpdate = lib.filter (i: !(lib.elem i inputsToIgnore)) (lib.attrNames inputs);
      inputsToUpdateStr = lib.concatStringsSep " " inputsToUpdate;
    in
    ''
      # Root cannot unlock the passphrase-protected SSH key, so fetch over HTTPS.
      # Drop the previous update's flake.lock so the fast-forward merge applies.
      git -C ${config.system.autoUpgrade.flake} checkout -- flake.lock
      git -C ${config.system.autoUpgrade.flake} fetch https://git.felschr.com/felschr/nixos-config.git main
      git -C ${config.system.autoUpgrade.flake} merge --ff-only FETCH_HEAD
      nix flake update ${inputsToUpdateStr} --flake ${config.system.autoUpgrade.flake}
    '';

  environment.systemPackages = with pkgs; [
    unstable.nix-tree
  ];
}
