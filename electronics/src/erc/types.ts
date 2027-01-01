// Structured Electrical Rule Checking (ERC) diagnostics and metrics for boards.

export type ErcSeverity = "error" | "warning";

export type ErcCategory =
  | "thermal-pad"
  | "manufacturing"
  | "power-short"
  | "floating-power-pin"
  | "voltage-domain"
  | "ampacity"
  | "decoupling"
  | "termination"
  | "differential-pair"
  | "connector-keepout"
  | "copper-keepout"
  | "high-voltage-clearance"
  | "isolation"
  | "build";

export interface NetDomain {
  role: "ground" | "power" | "signal";
  /** Nominal DC voltage in Volts (0 for ground, positive/negative for known rails, null if unspecified). */
  voltageV: number | null;
  /** Canonical label for diagnostics (e.g. "24V", "3.3V", "GND", "VCC"). */
  label: string;
}

export interface ErcDiagnostic {
  code: string;
  severity: ErcSeverity;
  category: ErcCategory;
  message: string;
  fix?: string;
  board?: string;
  component?: string;
  connector?: string;
  pins?: string[];
  nets?: string[];
  distanceMm?: number;
  skewMm?: number;
  maxSkewMm?: number;
  currentA?: number;
  ampacityA?: number;
  temperatureRiseC?: number;
  limitRiseC?: number;
  traceWidthMm?: number;
  requiredWidthMm?: number;
  viaCount?: number;
  powerW?: number;
  copperAreaMm2?: number;
  peakVoltageV?: number;
  clearanceMm?: number;
  requiredClearanceMm?: number;
  layer?: string;
  features?: string[];
  /** Board coordinates in mm. */
  at?: [number, number];
  /** Trace ampacity: each wire over its rating on the layer, worst first, as board coordinates in mm. */
  segments?: { trace: string; from: [number, number]; to: [number, number]; widthMm: number; currentA: number }[];
  /** Trace ampacity: the net's whole budget, where currentA is the lesser load of one branch. */
  netCurrentA?: number;
  /** Trace ampacity: the pads a wire too narrow for its load runs between, with no room to widen. */
  between?: string[];
  voltageV?: number;
}

export interface TraceLocation {
  trace: string;
  segment: number;
  layer: string;
  from: [number, number];
  to: [number, number];
  widthMm: number;
  copperWeightOz: number;
}

export interface TraceMetrics {
  board: string;
  nets: string[];
  netCurrentA: number;
  model: "IPC-2152 Fig 5-2 estimate";
  warnTempRiseC: number;
  maxTempRiseC: number;
  /** Index in segments, independent of which wire runs hottest. */
  narrowest: number;
  segments: Array<TraceLocation & {
    currentA: number;
    loadBasis: "solved" | "branch upper bound" | "net budget";
    currentDensityAperMm2: number;
    temperatureRiseC: number | null;
    riseRange?: string;
    requiredWidthMm: number | null;
    status: "ok" | "warning" | "error" | "outside fit";
  }>;
}

/** IPC-2152 cross-section estimates for features without trace endpoints. */
export interface CopperMetric extends Pick<TraceMetrics, "board" | "nets" | "netCurrentA" | "model" | "warnTempRiseC" | "maxTempRiseC"> {
  kind: "pour" | "spoke" | "via" | "plated_hole";
  features: string[];
  layer: string;
  currentA: number;
  copperAreaMm2: number;
  requiredAreaMm2: number | null;
  temperatureRiseC: number | null;
  riseRange?: string;
  status: TraceMetrics["segments"][number]["status"];
}

export interface ErcReport {
  copperMetrics?: CopperMetric[];
  traceMetrics?: TraceMetrics[];
  unratedRails?: Array<{ board: string; nets: string[]; narrowest: TraceLocation }>;
  ok: boolean;
  errors: ErcDiagnostic[];
  warnings: ErcDiagnostic[];
  /** Supply and ground pins the design marks not-connected, so left open without an error: "board: U1.VIN_5V". */
  notConnected?: string[];
  summary: {
    boardsChecked: number;
    netsAnalyzed: number;
    errorCount: number;
    warningCount: number;
  };
}

export interface CopperOptions {
  /** Datasheet or validated layout requirements at the stated dissipation. */
  exposedPads?: Record<string, {
    pin: string;
    net: string;
    powerW: number;
    minVias?: number;
    minPourMm2?: number;
  }>;
  /** Continuous current budget per net, in amperes. */
  netCurrentsA?: Record<string, number>;
  /**
   * Continuous current per pin, in amperes: "J3.pin3" (or "J3.3", "J3.GND"), or "J3" for each of
   * its pins. A branch of a budgeted net is then rated at what the pins past it draw.
   */
  pinCurrentsA?: Record<string, number>;
  /** Outer (top and bottom) copper, in ounces: what a fab is told as "outer copper". */
  copperWeightOz?: number;
  /** Inner-layer copper, in ounces. Unset: the recorded stackup's inner foil, else 0.5 oz. */
  innerCopperWeightOz?: number;
  viaPlatingUm?: number;
  warnTempRiseC?: number;
  maxTempRiseC?: number;
}

export type Fabricator = "jlcpcb" | "oshpark" | "pcbway";

/** The board contract's `electrical` block: working voltages and insulation conditions, the ERC options of these names. */
export type ElectricalOptions = Pick<ErcOptions, "netVoltages" | "netAcRmsV" | "mainsRmsV" | "externalCoating" | "altitudeM" | "isolationDomains" | "isolationDevices" | "accessibleMetal">;

export interface ErcOptions extends CopperOptions {
  keepouts?: import("../contract.ts").Contract["keepouts"];
  /** Screen the routed board for this fabrication service. */
  fabricator?: Fabricator;
  /** Per-connector plug or boot envelope, measured outward from the mating face. */
  connectorKeepouts?: Record<string, { widthMm: number; depthMm: number }>;
  /** PCB length matching in mm. An explicit source_bus limit takes precedence. */
  maxPairSkewMm?: number;
  /** Override nominal voltages for named nets (e.g. { "VIN_RAW": 24, "VLOGIC": 3.3 }). */
  netVoltages?: Record<string, number>;
  /** Sinusoidal AC RMS overrides. Bare AC_L / AC_N use mainsRmsV (default 240). */
  netAcRmsV?: Record<string, number>;
  mainsRmsV?: number;
  /** External copper only. Ordinary solder mask does not establish a permanent polymer coating. */
  externalCoating?: "uncoated" | "permanent-polymer" | "conformal";
  altitudeM?: number;
  /** Assign named nets to opposite sides of an isolation barrier. */
  isolationDomains?: Record<string, "PRIMARY" | "HV" | "MAINS" | "SECONDARY" | "SELV" | "LOGIC">;
  /** Components allowed across the barrier, by reference designator. */
  isolationDevices?: string[];
  /** Keepouts, cutouts or plated holes occupied by accessible metal, or "outline" for the board perimeter. */
  accessibleMetal?: string[];
  /** Voltage difference tolerance in Volts before two rails are considered incompatible domains (default 0.15 V). */
  voltageToleranceV?: number;
}
