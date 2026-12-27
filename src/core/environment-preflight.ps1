$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$out = @{ build = $null; ubr = $null; hwSchMode = $null; hagsEffective = $null; adapters = $null; desktopWddm = $null }
try {
  $cv = Get-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -ErrorAction Stop
  $out.build = $cv.CurrentBuildNumber
  $out.ubr = $cv.UBR
} catch {}
try {
  $out.hwSchMode = (Get-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\GraphicsDrivers' -Name 'HwSchMode' -ErrorAction Stop).HwSchMode
} catch {}
# Flush independent stages. A slow CIM query or driver probe must not
# discard the earlier fields when the host cancels at its deadline.
function Write-Snapshot {
  [Console]::WriteLine(($out | ConvertTo-Json -Depth 4 -Compress))
  [Console]::Out.Flush()
}
Write-Snapshot
try {
  $out.adapters = @(Get-CimInstance Win32_VideoController -ErrorAction Stop |
    Select-Object Name, PNPDeviceID, DriverVersion, AdapterCompatibility)
} catch {}

Write-Snapshot

# Query the desktop adapter's WDDM version and kernel-effective HAGS state
# (KMTQAITYPE_WDDM_2_7_CAPS) directly from dxgkrnl rather than inferring active
# scheduling from the optional HwSchMode registry override alone.
try {
  Add-Type -ErrorAction Stop -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class NeuralFrameDesktopAdapter {
  [StructLayout(LayoutKind.Sequential)]
  struct Adapter { public IntPtr dc; public uint handle, luidLow, luidHigh, sourceId; }
  [StructLayout(LayoutKind.Sequential)]
  struct AdapterInfo { public uint handle, luidLow; public int luidHigh; public uint numSources; public int presentMoveRegionsPreferred; }
  [StructLayout(LayoutKind.Sequential)]
  struct EnumAdapters2 { public uint numAdapters; public IntPtr adapters; }
  [StructLayout(LayoutKind.Sequential)]
  struct Query { public uint handle, type; public IntPtr data; public uint size; }
  [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr window);
  [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr window, IntPtr dc);
  [DllImport("gdi32.dll")] static extern int D3DKMTOpenAdapterFromHdc(ref Adapter adapter);
  [DllImport("gdi32.dll")] static extern int D3DKMTEnumAdapters2(ref EnumAdapters2 arg);
  [DllImport("gdi32.dll")] static extern int D3DKMTQueryAdapterInfo(ref Query query);
  [DllImport("gdi32.dll")] static extern int D3DKMTCloseAdapter(ref uint handle);

  const uint KMTQAITYPE_DRIVERVERSION = 13;
  const uint KMTQAITYPE_ADAPTERTYPE = 15;
  const uint KMTQAITYPE_WDDM_2_7_CAPS = 70;

  static bool QueryU32(uint handle, uint type, out uint value) {
    value = 0;
    IntPtr data = Marshal.AllocHGlobal(sizeof(uint));
    try {
      Marshal.WriteInt32(data, 0);
      var query = new Query { handle = handle, type = type, data = data, size = sizeof(uint) };
      if (D3DKMTQueryAdapterInfo(ref query) != 0) return false;
      value = unchecked((uint)Marshal.ReadInt32(data));
      return true;
    } finally { Marshal.FreeHGlobal(data); }
  }

  public static int GetDriverModel() {
    IntPtr dc = GetDC(IntPtr.Zero);
    if (dc == IntPtr.Zero) return 0;
    try {
      var adapter = new Adapter { dc = dc };
      if (D3DKMTOpenAdapterFromHdc(ref adapter) != 0) return 0;
      try {
        uint version;
        return QueryU32(adapter.handle, KMTQAITYPE_DRIVERVERSION, out version) ? unchecked((int)version) : 0;
      } finally { D3DKMTCloseAdapter(ref adapter.handle); }
    } finally { ReleaseDC(IntPtr.Zero, dc); }
  }

  public static string GetHagsEffective() {
    bool anyHardware = false, anySupported = false, anyEnabled = false;
    var en = new EnumAdapters2 { numAdapters = 0, adapters = IntPtr.Zero };
    if (D3DKMTEnumAdapters2(ref en) == 0 && en.numAdapters > 0 && en.numAdapters <= 256) {
      int sz = Marshal.SizeOf(typeof(AdapterInfo));
      IntPtr buf = Marshal.AllocHGlobal(sz * (int)en.numAdapters);
      try {
        en.adapters = buf;
        if (D3DKMTEnumAdapters2(ref en) == 0) {
          for (int i = 0; i < (int)en.numAdapters; i++) {
            var info = (AdapterInfo)Marshal.PtrToStructure(IntPtr.Add(buf, i * sz), typeof(AdapterInfo));
            try {
              uint adapterType;
              if (!QueryU32(info.handle, KMTQAITYPE_ADAPTERTYPE, out adapterType)) continue;
              // Hardware render adapters only (exclude software WARP and indirect virtual displays).
              if ((adapterType & 0x1) == 0 || (adapterType & 0x4) != 0 || (adapterType & 0x40) != 0) continue;
              anyHardware = true;
              uint caps;
              if (!QueryU32(info.handle, KMTQAITYPE_WDDM_2_7_CAPS, out caps)) continue;
              if ((caps & 0x2) != 0) anyEnabled = true;
              if ((caps & 0x1) != 0) anySupported = true;
            } finally { D3DKMTCloseAdapter(ref info.handle); }
          }
        }
      } finally { Marshal.FreeHGlobal(buf); }
    }
    if (!anyHardware) {
      IntPtr dc = GetDC(IntPtr.Zero);
      if (dc != IntPtr.Zero) {
        try {
          var adapter = new Adapter { dc = dc };
          if (D3DKMTOpenAdapterFromHdc(ref adapter) == 0) {
            try {
              uint adapterType, caps;
              bool isSoftware = QueryU32(adapter.handle, KMTQAITYPE_ADAPTERTYPE, out adapterType) && (adapterType & 0x4) != 0;
              if (!isSoftware && QueryU32(adapter.handle, KMTQAITYPE_WDDM_2_7_CAPS, out caps)) {
                if ((caps & 0x2) != 0) anyEnabled = true;
                if ((caps & 0x1) != 0) anySupported = true;
              }
            } finally { D3DKMTCloseAdapter(ref adapter.handle); }
          }
        } finally { ReleaseDC(IntPtr.Zero, dc); }
      }
    }
    if (anyEnabled) return "enabled";
    if (anySupported) return "disabled";
    return null;
  }
}
'@
  $out.desktopWddm = [NeuralFrameDesktopAdapter]::GetDriverModel()
  $out.hagsEffective = [NeuralFrameDesktopAdapter]::GetHagsEffective()
} catch {}
Write-Snapshot
