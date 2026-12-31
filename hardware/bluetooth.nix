{
  config,
  lib,
  pkgs,
  ...
}:

{
  hardware.bluetooth.enable = true;
  hardware.bluetooth.settings = {
    General = {
      Enable = "Source,Sink,Media,Socket";
    };
  };

  # UGREEN BT6.0 Adapter (Barrot 33fa:0012) drops off the USB bus on autosuspend
  services.udev.extraRules = ''
    SUBSYSTEM=="usb", ATTR{idVendor}=="33fa", ATTR{idProduct}=="0012", ATTR{power/autosuspend_delay_ms}="-1"
  '';
}
