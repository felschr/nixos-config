{
  config,
  lib,
  pkgs,
  inputs,
  ...
}:

let
  # frontend port is no longer set in YAML by the NixOS module; defaults to 8123
  port = 8123;
  devices = {
    zigbee = "/dev/serial/by-id/usb-ITEAD_SONOFF_Zigbee_3.0_USB_Dongle_Plus_V2_20231009144806-if00";
    thread = "/dev/serial/by-id/usb-ITEAD_SONOFF_Zigbee_3.0_USB_Dongle_Plus_V2_20231009150648-if00";
  };

  # local_openai 1.18.0 only sets entry.runtime_data after its startup models
  # probe succeeds; config flows then crash when the local endpoint is down.
  localOpenai = pkgs.unstable.home-assistant-custom-components.local_openai.overrideAttrs (old: {
    patches = (old.patches or [ ]) ++ [ ./patches/local_openai-runtime-data.patch ];
  });
in
{
  disabledModules = [ "services/home-automation/home-assistant.nix" ];

  imports = [
    "${inputs.nixpkgs-unstable}/nixos/modules/services/home-automation/home-assistant.nix"
    ./wyoming.nix
    # ./esphome.nix # HINT currently unused
  ];

  # just installed for ConBee firmware updates
  environment.systemPackages = with pkgs; [ deconz ];

  services.caddy.virtualHosts."${config.networking.domain}" = {
    extraConfig = ''
      encode zstd gzip
      header Strict-Transport-Security "max-age=31536000; includeSubDomains"
      reverse_proxy [::1]:${toString port} {
        flush_interval -1
      }
    '';
  };

  services.home-assistant = {
    enable = true;
    package = pkgs.unstable.home-assistant.overrideAttrs (oldAttrs: {
      doInstallCheck = false;
    });
    extraComponents = [
      "default_config"
      "marketplace"
      "otp"
      "upnp"
      "zha"
      "thread"
      "otbr"
      "matter"
      # "esphome" # HINT currently unused
      "homekit_controller"
      "fritz"
      "roku"
      "sonos"
      "onvif"
      "reolink"
      "brother"
      "ipp"
      "withings"
      "media_source"
      "alarm_control_panel"
      "assist_pipeline"
      "wyoming"
      "todo"
      "local_todo"
      "shopping_list"
      "llama_cpp"
      "mcp_server"
      "music_assistant"
    ];
    extraPackages =
      ps: with ps; [
        h2 # required by local_openai's HTTP/2 client
        pyqrcode
        paho-mqtt # required by the alarmo custom component
      ];
    customComponents = with pkgs.unstable.home-assistant-custom-components; [
      alarmo
      adaptive_lighting
      ingress
      localOpenai
    ];
    customLovelaceModules = with pkgs.unstable.home-assistant-custom-lovelace-modules; [
      auto-entities
    ];
    config = {
      homeassistant = {
        name = "Home";
        latitude = "!secret latitude";
        longitude = "!secret longitude";
        elevation = 42;
        unit_system = "metric";
        country = "DE";
        temperature_unit = "C";
        external_url = "https://home.felschr.com";
        internal_url = "http://home-server:8123";
        media_dirs.media = "/media";
        allowlist_external_dirs = [
          "/tmp"
          "/media"
        ];
      };
      default_config = { };
      "automation editor" = "!include automations.yaml";
      "scene editor" = "!include scenes.yaml";
      "script editor" = "!include scripts.yaml";
      recorder.purge_keep_days = 60;
      zha = {
        database_path = "/var/lib/hass/zigbee.db";
        enable_quirks = true;
        custom_quirks_path = "${config.services.home-assistant.configDir}/zha_quirks/";
        zigpy_config.ota = {
          extra_providers = [
            { type = "ikea"; }
            { type = "sonoff"; }
            { type = "ledvance"; }
          ];
        };
      };
      conversation = {
        intents = { };
      };
      ingress = {
        "matter" = {
          title = "Matter Server";
          icon = "mdi:home-automation";
          ui_mode = "toolbar";
          url = "http://127.0.0.1:${toString config.services.matter-server.port}/";
        };
        "otbr" = {
          title = "OpenThread Border Router";
          icon = "mdi:home-automation";
          ui_mode = "toolbar";
          url = "http://127.0.0.1:${toString config.services.openthread-border-router.web.listenPort}/";
        };
      };
    };
    # configWritable = true; # doesn't work atm
  };

  services.matter-server = {
    enable = true;
    # storage-path defaults to /var/lib/matter-server
    extraArgs.bluetooth-adapter = "0";
  };

  services.openthread-border-router = {
    enable = true;
    radio = {
      device = devices.thread;
      baudRate = 460800;
      extraDevices = [ "trel://enp2s0" ];
    };
    backboneInterfaces = [
      "enp2s0"
      "wlo1"
    ];
    web.enable = true;
  };

  # systemd-resolved is already providing mDNS, but avahi seems to be required for otbr
  services.avahi.enable = lib.mkOverride 40 true;

  networking.firewall.allowedTCPPorts = [
    port # Home Assistant frontend
    1400 # Sonos discovery
  ];
  networking.firewall.allowedUDPPorts = [
    5353 # mDNS
  ];

  age.secrets.hass-secrets = {
    file = ../../secrets/hass/secrets.age;
    path = "/var/lib/hass/secrets.yaml";
    owner = "hass";
    group = "hass";
  };
}
