{ inputs, ... }:
{
  perSystem =
    { self', pkgs, ... }:
    {
      packages = {
        deconz = pkgs.qt5.callPackage ./deconz { };
        ytmusic-free-provider = pkgs.callPackage ./ytmusic-free-provider { };
      };

      apps = {
        deconz = inputs.flake-utils.lib.mkApp { drv = self'.packages.deconz; };
      };
    };
}
