{ self, inputs, ... }:

{
  flake = {
    overlays.default = final: prev: {
      unstable = import inputs.nixpkgs-unstable {
        inherit (prev.stdenv.hostPlatform) system;
        config = {
          allowUnfree = true;
          # zotero needs the prebuilt Firefox 140 ESR, EOL 2026-10-13 (nixpkgs#595059)
          # TODO: remove once zotero ships with a maintained Firefox ESR (zotero 11, ESR 153)
          permittedInsecurePackages = [ "firefox-esr-140-bin-unwrapped-140.17.0esr" ];
          # calibre-web still needs flask-wtf with the pinned wtforms
          problems.handlers."flask-wtf".broken = "warn";
        };
      };
      inherit (inputs.self.packages.${prev.stdenv.hostPlatform.system})
        deconz
        ytmusic-free-provider
        ;
      vimPlugins = prev.vimPlugins // final.callPackage ../pkgs/vim-plugins { inherit inputs; };
    };
    pkgsFor =
      system:
      import inputs.nixpkgs {
        inherit system;
        overlays = [ self.overlays.default ];
        config.allowUnfree = true;
      };
  };

  perSystem =
    { system, ... }:
    {
      _module.args.pkgs = self.pkgsFor system;
    };
}
