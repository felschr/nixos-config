{
  config,
  pkgs,
  lib,
  ...
}:

let
  forgejoCfg = config.services.forgejo;
  domain = forgejoCfg.settings.server.DOMAIN;
  forgejo = lib.getExe forgejoCfg.package;
  registrationDir = "/var/lib/forgejo-runner-registration";
  uuidPlaceholder = "__FORGEJO_RUNNER_UUID__";
in
{
  services.forgejo-runner.instances.local = {
    enable = true;
    settings = {
      server.connections.default = {
        url = "https://${domain}";
        # forgejo-runner 13.3.0 does not resolve `file:` URLs for uuid.
        uuid = lib.mkForce uuidPlaceholder;
      };
      runner.labels = [ "native:host" ];
      container.network = "host";
    };
    # LoadCredential reads these as root, so root-only runtime files are fine.
    secrets.server.connections.default = {
      uuid = "/run/forgejo/forgejo-runner-uuid";
      token_url = "/run/forgejo/forgejo-runner-token";
    };
    hostPackages = with pkgs; [
      bash
      coreutils
      curl
      gawk
      gitMinimal
      gnused
      nodejs
      wget
      nix
    ];
  };

  # The runner's host jobs invoke nix. Its service uses DynamicUser, so the
  # generated user name matches the unit name.
  nix.settings.allowed-users = [ "forgejo-runner-local" ];
  nix.settings.trusted-users = [ "forgejo-runner-local" ];

  # Offline registration: keep one stable uuid/secret pair across restarts.
  # forgejo-cli actions register is idempotent for the same secret.
  systemd.services.forgejo = {
    # postStart runs as the forgejo user under ProtectSystem=strict, so it
    # cannot create the directory itself; systemd owns creation and chown.
    serviceConfig = {
      StateDirectory = "forgejo-runner-registration";
      StateDirectoryMode = "0700";
    };
    postStart = lib.mkBefore ''
      set -eu
      ${pkgs.bash}/bin/bash -c '(while ! ${pkgs.netcat-openbsd}/bin/nc -z -U ${forgejoCfg.settings.server.HTTP_ADDR}; do echo "Waiting for unix ${forgejoCfg.settings.server.HTTP_ADDR} to open..."; sleep 2; done); sleep 2'
      if [ ! -s ${registrationDir}/secret ]; then
        ${forgejo} forgejo-cli actions generate-secret > ${registrationDir}/secret
        ${pkgs.coreutils}/bin/chmod 0600 ${registrationDir}/secret
      fi
      ${forgejo} forgejo-cli actions register \
        --secret-file ${registrationDir}/secret \
        --name ${lib.escapeShellArg config.networking.hostName} > ${registrationDir}/uuid.tmp
      # Only replace the stable uuid once registration succeeded.
      ${pkgs.coreutils}/bin/mv -f ${registrationDir}/uuid.tmp ${registrationDir}/uuid
      ${pkgs.coreutils}/bin/install -m 0600 ${registrationDir}/secret /run/forgejo/forgejo-runner-token
      ${pkgs.coreutils}/bin/install -m 0600 ${registrationDir}/uuid /run/forgejo/forgejo-runner-uuid
    '';
  };

  systemd.services."forgejo-runner-local" = {
    wants = [ "forgejo.service" ];
    after = [ "forgejo.service" ];
    serviceConfig = {
      # host jobs run nix builds through the daemon, keep them in the build slice
      Slice = "nix-builds.slice";
      ExecStart = lib.mkForce (
        toString (
          pkgs.writeShellScript "forgejo-runner-local-start" ''
            set -eu
            umask 077
            uuid=$(cat "$CREDENTIALS_DIRECTORY/server__connections__default__uuid")
            sed "s|${uuidPlaceholder}|$uuid|" ${config.services.forgejo-runner.instances.local.configFile} > "$HOME/config.yaml"
            exec ${lib.getExe config.services.forgejo-runner.package} daemon --config "$HOME/config.yaml"
          ''
        )
      );
    };
  };
}
