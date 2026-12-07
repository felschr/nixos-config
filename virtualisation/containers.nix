{ pkgs, lib, ... }:

{
  # Enable /etc/containers configuration (used by podman, cri-o, etc.)
  virtualisation.containers.enable = true;
  virtualisation.containers.containersConf.settings = {
    # Create unique User Namespace for the container
    containers.userns = "auto";
    engine = {
      conmon_env_vars = [ "PATH=${lib.makeBinPath [ pkgs.gvisor ]}" ];
      runtimes.runsc = [ "${pkgs.gvisor}/bin/runsc" ];
      runtime = "runsc";
    };
  };
  virtualisation.containers.storage = {
    settings.storage = {
      driver = "overlay";
      # SUB_UID_MAX: https://man7.org/linux/man-pages/man5/login.defs.5.html
      options.auto-userns-max-size = 600100000;
    };
    # rootful podman keeps its own graphroot/runroot
    rootful.settings.storage = {
      graphroot = "/var/lib/containers/storage";
      runroot = "/run/containers/storage";
    };
  };
  virtualisation.containers.registries.settings = {
    unqualified-search-registries = [ "docker.io" ];
  };

  # Increase sub{u,g}id range
  users.users."containers" = {
    isSystemUser = true;
    group = "containers";
    subUidRanges = [
      {
        startUid = 60100000;
        count = 60000000;
      }
    ];
    subGidRanges = [
      {
        startGid = 60100000;
        count = 60000000;
      }
    ];
  };

  users.groups.containers = { };
}
