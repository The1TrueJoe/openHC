// The client: MQTT for IO, REST for everything else.
//
// IO control is MQTT and only MQTT. The topics this page publishes and
// subscribes to are byte-for-byte the ones Home Assistant or a Node-RED flow
// would use, so there is one set of semantics to document and one to get right
// — rather than a bespoke browser protocol kept in step with the MQTT one
// forever.
//
// REST keeps what MQTT is bad at: what the board IS (needed before you know
// which topics exist) and how it is CONFIGURED (editing your own transport over
// that transport is a good way to lose a controller).
//
// Everything is same-origin. webd proxies both `/iod/*` and `/mqtt` through to
// the IO server, so the whole GUI needs exactly one port reachable — the one it
// was served from.
import mqtt, { type MqttClient } from 'mqtt';
import { toast, toastError } from './toast';

const HTTP = `${location.origin}/iod`;
/* Telemetry is a DIFFERENT daemon behind a different mount. Deriving it from
   HTTP gave /iod/sys/api/now, which 404s — webd proxies /sys to sysmond and
   /iod to iod, and they are not nested. */
const SYS = `${location.origin}/sys`;
/* audiod's configuration REST, proxied by webd at /audio. */
const AUDIO = `${location.origin}/audio`;
/* switchd's configuration REST, proxied by webd at /switch (switch boards only). */
const SWITCH = `${location.origin}/switch`;
/* storaged's REST (external drives, the SMB share), proxied at /storage. */
const STORAGE = `${location.origin}/storage`;
const WS_BASE = `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/mqtt`;

/** Set when the daemon runs with IOD_TOKEN. Read from the page URL so a
 *  protected controller can be opened with ?token=… without a login screen the
 *  firmware has nowhere to store an account for. */
const token = new URLSearchParams(location.search).get('token') ?? '';
const auth = (u: string) => (token ? `${u}${u.includes('?') ? '&' : '?'}token=${encodeURIComponent(token)}` : u);
const WS = auth(WS_BASE);

export type Backend = 'mcu' | 'gpio' | 'none';

export interface SerialPort {
  dev: string | null;
  label: string;
  baud: number;
  /** 'host' — a real tty on a SoC UART. 'mcu' — a tty the gpio-ohc-iomcu
   *  driver mux-es over the IO protocol's UART opcodes (shown with a "via
   *  MCU" hint). Both are openable; `dev === null` is the only non-bridgeable
   *  case. */
  transport: 'host' | 'mcu';
  /** What THIS port will actually run at. Per port, not one global list: a
   *  host 16550A and a UART reached over the IO microcontroller's protocol do
   *  not have the same ceiling. */
  bauds: number[];
}

/** Exactly what the board has. A section is ABSENT when the count is zero —
 *  that is the contract, and it is why the UI can render without knowing what
 *  model it is talking to. */
export interface Capabilities {
  board: string;
  hostname: string;
  backend: Backend;
  mcu_linked: boolean;
  ir?: { out: number; blaster: number; total: number; combo: number; receiver: number;
         jacks?: { jack: number; label: string; serial: number; mode: 'ir' | 'serial' | null }[];
         front?: { send: boolean; receive: boolean };
         /** Always `lirc`: each emitter is its own kernel device. */
         via?: 'lirc';
         /** One entry per kernel IR node, named so a port can be matched to the
          *  device an operator would open with ir-ctl. */
         devices?: { name: string; device: string }[] };
  /** Front-panel LEDs, as the kernel registered them — not board.env geometry,
   *  so a board with no panel simply has no key here. */
  leds?: { slug: string; name: string; colour: string; function: string;
           max: number; trigger: string }[];
  relays?: { count: number };
  contacts?: { count: number };
  serials?: SerialPort[];
  /** Audio, discovered at runtime (not board.env). Absent when the box has no
   *  sound card AND no receiver binaries — the same "nothing behind it" rule. */
  audio?: AudioStatus;
  /** The managed switch, discovered at runtime by probing switchd. Absent on a
   *  board with no DSA switch (switchd is not shipped there), so no Switch
   *  panel — the same "nothing behind it" rule. */
  switch?: SwitchOverview;
  /** External drives + the SMB share, when this board runs storaged. */
  storage?: StorageStatus;
  /** The board has the 'usbip' feature (set by the UI from /api/usbip). */
  usbip?: boolean;
  /** The on-screen web view, when this board has a display program. */
  display?: DisplayCfg;
}

// ── Managed switch (switchd) ────────────────────────────────────────────────

export type SwitchMode = 'managed' | 'isolated' | 'custom';

/** How an L3 interface gets its address. Matches switchd's internally-tagged
 *  serde enum: `{mode:'static',addr:'10.0.0.5/24'}`. */
export type Addressing =
  | { mode: 'dhcp' }
  | { mode: 'static'; addr: string; gw?: string }
  | { mode: 'none' };

export interface SwitchPortConfig {
  enabled: boolean;
  /** Address for a ROUTED port (isolated mode, or a custom port not bridged). */
  addressing?: Addressing;
  /** 802.1Q port VLAN id (custom + vlan_filtering). */
  pvid?: number;
  tagged?: number[];
  untagged?: number;
}

export interface SwitchBridgeConfig {
  name: string;
  stp: boolean;
  vlan_filtering: boolean;
  members: string[];
  addressing: Addressing;
}

export interface SwitchVlan {
  id: number;
  name?: string;
}

/** The persisted topology — what PUT /switch/api/switch/config takes. */
export interface SwitchConfig {
  mode: SwitchMode;
  bridge: SwitchBridgeConfig;
  ports: Record<string, SwitchPortConfig>;
  vlans: SwitchVlan[];
}

/** Live per-port state, read back from the kernel by switchd. `present` false
 *  means DSA never created the slave — the first thing to check. */
export interface SwitchPortStatus {
  name: string;
  present: boolean;
  carrier: boolean;
  operstate: string;
  speed?: number;
  duplex?: string;
  master?: string;
  admin_up: boolean;
  stats: {
    rx_bytes: number; tx_bytes: number;
    rx_packets: number; tx_packets: number;
    rx_errors: number; tx_errors: number;
  };
}

/** GET /switch/api/switch: saved config + live readback. The panel draws from
 *  this on load; live port updates then arrive over MQTT (`state/switch/...`). */
export interface SwitchOverview {
  mode: SwitchMode;
  bridge: {
    name: string; present: boolean; stp: boolean;
    vlan_filtering: boolean; members: string[]; addresses: string[];
  };
  ports: SwitchPortStatus[];
  vlans: SwitchVlan[];
  config: SwitchConfig;
}

/** What switchd's apply/PUT returns: what ran and anything that failed. */
export interface ApplyResult {
  ok: boolean;
  l3_iface?: string;
  steps: string[];
  errors: string[];
}

/** Software updates (updated, retained `system/update`). `installable` is
 *  false on boards with no on-box installer yet (they update with ohc-flash).
 *  `image` is what the box runs and updates from: openHC's own image, or
 *  openhc-debian's (whose update re-adds Home Assistant afterwards: `addon`,
 *  state `finishing`). */
export interface UpdateStatus {
  channel: 'stable' | 'dev';
  board: string;
  image: 'openhc' | 'openhc-debian';
  current: string;
  latest: string | null;
  available: boolean;
  installable: boolean;
  addon: 'home-assistant' | 'music-assistant' | null;
  state: 'idle' | 'checking' | 'downloading' | 'installing' | 'rebooting' | 'finishing' | 'error';
  progress: number | null;
  error: string | null;
  checked_at: number | null;
}

/** One mounted filesystem on a plugged-in drive (storaged). */
export interface StorageVolume {
  id: string;
  /** The share name, and the folder under /media. */
  name: string;
  label: string;
  fs: string;
  bus: 'usb' | 'esata';
  drive: string;
  size_bytes: number;
  used_bytes?: number;
  mount?: string;
  read_only: boolean;
}

/** The SMB share settings and how to reach it. The password is write-only. */
export interface StorageShare {
  enabled: boolean;
  user: string;
  guest: boolean;
  host: string;
  smb: string;
  windows: string;
  /** The password generated on first start, until one is set (REST only). */
  initial_password?: string;
}

/** One entry in a folder on a drive (the file browser). */
export interface FileEntry {
  name: string;
  dir: boolean;
  size: number;
  /** Unix seconds. */
  modified: number;
}

export interface StorageStatus {
  volumes: StorageVolume[];
  share: StorageShare;
}

/** An ALSA playback device the receivers can be pointed at. `id` is what you
 *  pass to `aplay -D` / librespot `--device` (e.g. `hw:DSP`). */
export interface AudioOutput {
  id: string;
  name: string;
  card: number;
}

/** A network audio receiver. Spotify Connect and AirPlay are *receivers* —
 *  playback is driven from the phone — so `supports_transport` is honest about
 *  whether this build exposes play/pause at all (it does not, today). */
export interface AudioReceiver {
  id: 'librespot' | 'shairport';
  name: string;
  kind: 'spotify' | 'airplay';
  installed: boolean;
  running: boolean;
  supports_transport: boolean;
  supports_metadata: boolean;
  /** Whatever JSON a receiver's hook fed us; absent means nothing playing. */
  now_playing?: unknown;
}

/** A named jack: an ALSA PCM, labelled with the name the kernel gives it. */
/** One tone knob an output has: the software tone stage's bass/treble/balance,
 *  or on a DSP board those and its EQ bands. Live values arrive as
 *  `<base>/state/audio/<id>/<output>`; 0 is neutral. */
export interface ToneKnob {
  id: string;
  label: string;
  /** Knobs sharing a group are drawn together: "eq" is the graphic equaliser. */
  group?: string;
  min: number;
  max: number;
  /** "dB"; "balance": -100 (left only) .. 100 (right only); or "choice": an
   *  index into `choices` (a DSP selector such as its output mode). */
  unit: 'dB' | 'balance' | 'choice';
  choices?: string[];
}

export interface AudioPort {
  id: string;
  label: string;
  device: string;
  pcm: string;
  /** The output's tone knobs, in order; absent when it has no tone stage. */
  tone?: ToneKnob[];
}

/** A Spotify Connect or AirPlay endpoint: the name a phone shows, and the
 *  output it plays on. */
export interface AudioEndpoint {
  name: string;
  output: string;
}

/** A live route from an input to an output. */
export interface AudioRoute {
  input: string;
  output: string;
}

/** The configurable part of the map — what PUT /audio/api/audio/endpoints takes. */
export interface AudioEndpoints {
  spotify: AudioEndpoint[];
  airplay: AudioEndpoint[];
  routes: AudioRoute[];
  /** The music-library player (mpd over the drives on /media): 0 or 1. */
  library?: AudioEndpoint[];
  /** Sendspin players (sendspin-cli). */
  sendspin?: AudioEndpoint[];
  /** Squeezelite players (a Logitech Media Server / Music Assistant client). */
  squeezelite?: AudioEndpoint[];
}

/** One supervised process audiod runs for the map. */
export interface AudioInstance {
  tag: string;
  kind: 'spotify' | 'airplay' | 'sendspin' | 'squeezelite' | 'route' | 'library' | 'helper';
  name: string | null;
  input: string | null;
  output: string | null;
  running: boolean;
  /** Actually playing audio right now (a route: whenever it runs). */
  playing?: boolean;
}

/** audiod's endpoint map: the board's outputs/inputs, the configured
 *  endpoints, and what is running. Arrives over REST once and over MQTT
 *  (`<base>/state/audio/map`) whenever it changes. */
export interface AudioMap extends AudioEndpoints {
  rate: number;
  /** What a new endpoint is named after: "<product> <output label>". */
  product?: string;
  outputs: AudioPort[];
  inputs: AudioPort[];
  instances: AudioInstance[];
}

/** Now playing on one Spotify/AirPlay endpoint (`<base>/state/audio/meta/<tag>`). */
export interface AudioMeta {
  state?: 'playing' | 'paused' | 'stopped' | '';
  title?: string;
  artist?: string;
  album?: string;
  /** An absolute image URL (Spotify), or a path under audiod's API (AirPlay). */
  cover?: string;
  /** The phone or app driving it. */
  client?: string;
  duration_ms?: number;
}

/** The music-library player (`<base>/state/audio/library`). */
export interface LibraryState {
  state: 'play' | 'pause' | 'stop' | 'offline';
  elapsed_s?: number;
  /** When elapsed_s was read (Unix ms): the page runs the clock from there. */
  elapsed_at_ms?: number;
  duration_s?: number;
  position?: number;
  queue_length: number;
  random: boolean;
  repeat: boolean;
  updating: boolean;
}

/** A folder or track in the library (REST browse/search). */
export interface LibraryEntry {
  kind: 'dir' | 'file';
  path: string;
  title?: string;
  artist?: string;
  album?: string;
  duration_s?: number;
}

/** A displayable URL for `AudioMeta.cover`. */
/** A tone knob's live value on an output (0, neutral, until one arrives). */
export const toneValue = (audio: IoState['audio'], knob: string, output: string): number => {
  const m = audio?.[knob];
  const v = m && typeof m === 'object' ? (m as Record<string, unknown>)[output] : undefined;
  return typeof v === 'number' ? v : 0;
};

export const audioCover = (c: string) => (/^https?:\/\//.test(c) ? c : auth(`${AUDIO}/api/audio/${c}`));

/** `/api/audio`, and the shape inside `caps.audio`. `volume`/`now_playing` are
 *  only present when genuinely available, so the panel shows them conditionally. */
export interface AudioStatus {
  outputs: AudioOutput[];
  receivers: AudioReceiver[];
  /** The chosen output id, or null when the receivers follow the default PCM. */
  selected: string | null;
  volume?: number;
  /** Present on boards with named outputs: N endpoints mapped onto jacks. */
  map?: AudioMap | null;
}

/** What is carrying the IO. The kernel driver owns the link, so iod cannot ask
 *  the part who it is — these come from board.env and from the chip's presence. */
export interface McuInfo {
  chip: string;
  present: boolean;
  part: string | null;
  tty: string | null;
  baud: number | null;
}

export interface MqttConfig {
  bridge: boolean;
  url: string;
  username: string;
  password_set: boolean;
  ca_path: string;
  client_cert_path: string;
  client_key_path: string;
  prefix: string;
  client_id: string;
  discovery: string;
}

/** What the settings form may WRITE. `password_set` is read-only status, and
 *  `password` only ever travels in this direction — the daemon never sends a
 *  stored secret back to a page load. */
export type MqttWrite = Partial<Omit<MqttConfig, 'password_set'>> & { password?: string };

export interface ConfigDoc {
  mqtt: MqttConfig;
  /** Fields pinned by the environment. The UI shows these read-only rather
   *  than accepting an edit that a restart would silently discard. */
  pinned: string[];
  topics: { base: string };
}

/** Panel number for a zero-based array position.
 *
 *  Relays, contacts, IR ports and serial ports are labelled from 1 on the
 *  hardware, and the MQTT topics carry that number. Arrays here are indexed
 *  from 0, so this is the one place the two meet — the same boundary iod draws
 *  in mqtt::topics. */
export const panel = (i: number) => i + 1;

/** The mirrored state, keyed by PANEL NUMBER, exactly as the retained topics
 *  describe it — `state.relay["1"]` is the terminal marked 1. */
export interface IoState {
  relay?: Record<string, boolean>;
  contact?: Record<string, boolean>;
  led?: Record<string, number>;
  mcu?: { link?: boolean };
  serial?: Record<string, { baud?: number; viewers?: number }>;
  /** Live audio deltas: the selected output, the volume, and per-receiver
   *  running flags. The fuller picture (outputs, now-playing) comes over REST. */
  audio?: {
    output?: string;
    volume?: number;
    receiver?: Record<string, { running?: boolean }>;
    /** Boards with named outputs: the endpoint map, live. */
    map?: AudioMap;
    /** Output id → level 0..100: the one volume of that jack, which its
     *  AirPlay/Spotify endpoints' sliders also move. */
    level?: Record<string, number>;
    /** Output id → an announcement is playing (its music is ducked). */
    announcing?: Record<string, boolean>;
    /** Endpoint tag (`spotify-1`, `airplay-0`) → what it is playing. */
    meta?: Record<string, AudioMeta>;
    /** The library player's transport state. */
    library?: LibraryState;
    /** Input id → triggered on (playing to its default routes). */
    input?: Record<string, boolean>;
    /** Output id → tone, one entry per knob id the map lists for an output
     *  (`bass`, `treble`, `balance`, `eq1k`, ...): see toneValue(). */
    [knob: string]: unknown;
  };
  /** sysmond telemetry, republished by iod: the latest sample, the ring at one
   *  point a minute, and the fan. */
  health?: { now?: Telemetry; history?: History; fan?: FanStatus };
  /** External drives (storaged), live. */
  storage?: { volumes?: StorageVolume[]; share?: StorageShare };
  /** Return-to-stock availability (boards with the restore helper). */
  system?: { restore?: { available: boolean; openhc?: boolean; detail?: string }; update?: UpdateStatus };
  /** Live managed-switch state from switchd: the mode, the bridge, and each
   *  port's status keyed by name (`switch.port.lan1`). The fuller picture
   *  (saved config) comes over REST. */
  switch?: {
    mode?: SwitchMode;
    bridge?: SwitchOverview['bridge'];
    port?: Record<string, SwitchPortStatus>;
  };
}

async function j<T>(url: string, init?: RequestInit): Promise<T> {
  const r = await fetch(auth(url), init);
  if (!r.ok) {
    let detail = `${r.status}`;
    try { const b = await r.json(); if (b?.error) detail = b.error; } catch { /* not json */ }
    throw new Error(detail);
  }
  return r.json();
}

/** One telemetry sample from sysmond. `values` is positional against `series`,
 *  which is why the series list comes with it rather than being repeated per
 *  reading. */
export interface Series {
  slug: string;
  label: string;
  chip: string;
  kind: 'temp' | 'fan' | 'pwm';
}

export interface Telemetry {
  at: number | null;
  series: Series[];
  values: (number | null)[] | null;
  cpu: number | null;
  load1: number | null;
  mem_used_pct: number | null;
  mem_total_kb: number | null;
  uptime_s: number | null;
}

/** sysmond's in-RAM ring. `series` is sent ONCE and each sample's `v` is
 *  positional against it — the same compaction sysmond uses internally, which is
 *  why the labels do not repeat per sample. `held`/`capacity` describe the ring,
 *  not the window actually returned. */
export interface History {
  period_s: number;
  held: number;
  /** The REST ring reports its capacity; the minute-resolution copy on MQTT does not. */
  capacity?: number;
  series: Series[];
  samples: {
    at: number;
    v: (number | null)[];
    cpu: number | null;
    load1: number | null;
    mem_used_pct: number | null;
  }[];
}

/** Fan presence and mode. `available` is false on boards with no fan helper
 *  (the Health panel then shows only readings); `mode` is auto|manual and `pct`
 *  is the fan's current duty when a controllable fan is present. */
export interface FanStatus {
  available: boolean;
  mode?: 'auto' | 'manual';
  pct?: number | null;
  error?: string;
}

/** The opt-in on-panel web view. webd serves this on its OWN origin (not a
 *  proxied daemon), hence `location.origin/api/display` rather than one of the
 *  `/iod` `/sys` mounts. Off by default — the panel shows the splash until set. */
export interface DisplayCfg {
  enabled: boolean;
  url: string;
  /** Day/night for the on-panel view: the browser's own dark mode, so any page
   *  follows it. 'auto' is dark from sunset to sunrise at the box's location. */
  theme: 'auto' | 'light' | 'dark';
  /** IANA zone placing the box for 'auto' (its principal city's sun times). */
  timezone?: string;
  /** Exact location for 'auto', degrees; both or neither. Overrides the zone. */
  latitude?: number | null;
  longitude?: number | null;
  /** Read-only: the board has an on-screen display program (its Display tab). */
  available?: boolean;
  /** Read-only: the scheme in force now. */
  scheme?: 'light' | 'dark';
  /** Read-only: for 'auto', when it next flips (sunrise/sunset), Unix seconds. */
  next_change?: number | null;
}

/** USB/IP export (webd's own endpoint). Off by default. `devices` are the box's
 *  shareable USB devices — hubs and the box's own radios never appear. */
export interface UsbipDevice {
  busid: string;
  /** vid:pid */
  id: string;
  product: string;
  manufacturer: string;
  /** Bound to usbip-host right now. */
  exported: boolean;
}
export interface UsbipCfg {
  enabled: boolean;
  /** Busids to export (may name a device that is unplugged). */
  selected: string[];
  devices: UsbipDevice[];
  /** The board has the 'usbip' feature. */
  available: boolean;
}

/** What is plugged into the USB ports (webd's /api/usb), and what the box made of each. */
export type UsbUse =
  | { kind: 'storage'; block: string }
  | { kind: 'radio'; radio: string; tty: string }
  | { kind: 'serial'; tty: string }
  | { kind: 'network'; iface: string }
  | { kind: 'bluetooth'; hci: string }
  | { kind: 'input'; name: string }
  | { kind: 'audio'; card: string };
export interface UsbDevice {
  busid: string;
  id: string;
  manufacturer: string;
  product: string;
  /** Mbit/s */
  speed: string;
  class: string;
  uses: UsbUse[];
  shareable: boolean;
  exported: boolean;
}
export interface UsbState {
  devices: UsbDevice[];
  usbip: boolean;
}

export const rest = {
  usb: () => j<UsbState>(`${location.origin}/api/usb`),
  usbip: () => j<UsbipCfg>(`${location.origin}/api/usbip`),
  /** Saves and applies at once (usbipd up/down, devices bound/unbound); returns the new state. */
  setUsbip: (u: Pick<UsbipCfg, 'enabled' | 'selected'>) =>
    j<UsbipCfg>(`${location.origin}/api/usbip`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(u),
    }),
  /** Telemetry lives behind /sys, proxied by webd to sysmond on :7071. */
  telemetry: () => j<Telemetry>(`${SYS}/api/now`),
  /** The on-panel web view's current config (webd's own endpoint). */
  display: () => j<DisplayCfg>(`${location.origin}/api/display`),
  /** Turn the on-panel view on/off and set its URL; webd applies it immediately
   *  (reloads the display service) and persists it for the next boot. */
  setDisplay: (d: DisplayCfg) =>
    j<{ enabled: boolean; url: string; theme: DisplayCfg['theme']; applied: boolean }>(`${location.origin}/api/display`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(d),
    }),
  /** The telemetry ring. `seconds` trims the window; absent/0 is everything held. */
  history: (seconds?: number) =>
    j<History>(`${SYS}/api/history${seconds ? `?seconds=${seconds}` : ''}`),
  /** Fan presence/mode/duty. `available:false` on boards with no fan helper. */
  fan: () => j<FanStatus>(`${SYS}/api/fan`),
  /** audiod: outputs, inputs, the endpoint map, the receivers. Loaded once;
   *  live changes arrive over MQTT. */
  audio: () => j<AudioStatus>(`${AUDIO}/api/audio`),
  /** storaged: volumes and the share. Absent board feature = rejected. */
  storage: () => j<StorageStatus>(`${STORAGE}/api/storage`),
  /** The file browser. `path` is `<volume>/<path inside it>`. */
  files: (path: string) => j<FileEntry[]>(`${STORAGE}/api/files?path=${encodeURIComponent(path)}`),
  fileDownloadUrl: (path: string) => auth(`${STORAGE}/api/files/download?path=${encodeURIComponent(path)}`),
  fileMkdir: (path: string) => j<unknown>(`${STORAGE}/api/files/mkdir?path=${encodeURIComponent(path)}`, { method: 'POST' }),
  fileRename: (path: string, to: string) =>
    j<unknown>(`${STORAGE}/api/files/rename?path=${encodeURIComponent(path)}&to=${encodeURIComponent(to)}`, { method: 'POST' }),
  fileDelete: (path: string) => j<unknown>(`${STORAGE}/api/files?path=${encodeURIComponent(path)}`, { method: 'DELETE' }),
  /** Upload one file into folder `dir`, reporting progress 0..1. XHR, not
   *  fetch: fetch has no upload progress. */
  fileUpload: (dir: string, file: File, onProgress: (f: number) => void, overwrite = false) =>
    new Promise<void>((resolve, reject) => {
      const x = new XMLHttpRequest();
      const path = `${dir.replace(/\/+$/, '')}/${file.name}`;
      x.open('PUT', auth(`${STORAGE}/api/files/upload?path=${encodeURIComponent(path)}${overwrite ? '&overwrite=true' : ''}`));
      x.upload.onprogress = (e) => e.lengthComputable && onProgress(e.loaded / e.total);
      x.onload = () => {
        if (x.status >= 200 && x.status < 300) return resolve();
        let msg = `${x.status}`;
        try { msg = JSON.parse(x.responseText).error ?? msg; } catch { /* not json */ }
        reject(new Error(msg));
      };
      x.onerror = () => reject(new Error('upload failed (connection)'));
      x.send(file);
    }),
  saveShare: (u: { enabled?: boolean; user?: string; password?: string; guest?: boolean }) =>
    j<StorageShare>(`${STORAGE}/api/storage/share`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(u),
    }),
  libraryBrowse: (path: string) =>
    j<LibraryEntry[]>(`${AUDIO}/api/audio/library/browse?path=${encodeURIComponent(path)}`),
  librarySearch: (q: string) =>
    j<LibraryEntry[]>(`${AUDIO}/api/audio/library/search?q=${encodeURIComponent(q)}`),
  /** Replace the endpoint map (configuration). */
  saveEndpoints: (e: AudioEndpoints) =>
    j<AudioMap>(`${AUDIO}/api/audio/endpoints`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(e),
    }),
  /** Manual override, 0-100. Persists until released; fail-safe still applies. */
  fanSet: (pct: number) =>
    j<{ ok: boolean; mode?: string; pct?: number; error?: string }>(`${SYS}/api/fan/set`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ pct: Math.max(0, Math.min(100, Math.round(pct))) }),
    }),
  /** Release the fan back to its automatic curve. */
  fanAuto: () =>
    j<{ ok: boolean; mode?: string; error?: string }>(`${SYS}/api/fan/auto`, { method: 'POST' }),
  capabilities: () => j<Capabilities>(`${HTTP}/api/io`),
  mcu: () => j<McuInfo>(`${HTTP}/api/io/mcu`),
  config: () => j<ConfigDoc>(`${HTTP}/api/config`),
  saveConfig: (mqtt: MqttWrite) =>
    j<{ ok: boolean }>(`${HTTP}/api/config`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ mqtt }),
    }),

  /** switchd: the managed switch's live state + saved topology. Loaded once;
   *  live port changes arrive over MQTT. Absent (rejects) on non-switch boards. */
  switch: () => j<SwitchOverview>(`${SWITCH}/api/switch`),
  /** Replace the switch topology (configuration). Validated + applied by switchd;
   *  returns what ran. A 400 carries `{errors}` explaining why it was refused. */
  saveSwitchConfig: (c: SwitchConfig) =>
    j<ApplyResult>(`${SWITCH}/api/switch/config`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(c),
    }),

  /** Return-to-stock. `available` is false on boards with no CEFDK/MFH (the UI
   *  then shows nothing); `openhc` true means the install's MFH item is present
   *  and a restore would do something. */
  restoreStatus: () =>
    j<{ available: boolean; openhc?: boolean; detail?: string; reason?: string }>(
      `${HTTP}/api/system/restore`,
    ),
  /** DESTRUCTIVE, one-way: the controller reboots to stock. */
  restoreStock: () =>
    j<{ started: boolean; note?: string }>(`${HTTP}/api/system/restore/stock`, { method: 'POST' }),
};

/** `ON`/`OFF` become booleans, digits become numbers, JSON objects/arrays are
 *  parsed, everything else stays a string. iod publishes scalars bare so a
 *  shell script can read them without a JSON parser, and anything structured as
 *  JSON (mqtt/topics.rs `payload`); this is the other half of that bargain.
 *  Without the JSON half, a structured value (the audio endpoint map) arrived
 *  as a string and the panel rendering it crashed. */
function decode(raw: string): unknown {
  if (raw === 'ON') return true;
  if (raw === 'OFF') return false;
  if (raw !== '' && !Number.isNaN(Number(raw))) return Number(raw);
  const c = raw[0];
  if (c === '{' || c === '[') {
    try { return JSON.parse(raw); } catch { /* not JSON after all: keep the text */ }
  }
  return raw;
}

export class Io {
  state: IoState = {};
  connected = false;
  base = '';
  lastError: string | null = null;
  #lost = false;

  #c: MqttClient | null = null;
  #onChange = new Set<() => void>();
  #onEvent = new Set<(topic: string, data: any) => void>();
  /** Subtrees under the base that are not iod's: the radio bridges' own
   *  topics (`zigbee/...`, `zwave/...`), in the shape their projects define. */
  #trees = new Map<string, Set<(tail: string, body: string) => void>>();

  /** Re-render hook; every retained or live state message calls these. */
  watch(fn: () => void) {
    this.#onChange.add(fn);
    return () => this.#onChange.delete(fn);
  }
  /** Events, which are not state: IR received, serial bytes. `topic` is the
   *  part after `<base>/event/`. */
  onEvent(fn: (topic: string, data: any) => void) {
    this.#onEvent.add(fn);
    return () => this.#onEvent.delete(fn);
  }

  connect(base: string) {
    if (this.#c) return;
    this.base = base;
    const c = mqtt.connect(WS, {
      protocolVersion: 4,
      // The API token doubles as the MQTT password: one secret for the box.
      password: token || undefined,
      username: token ? 'openhc' : undefined,
      reconnectPeriod: 2000,
      clean: true,
    });
    this.#c = c;

    c.on('connect', () => {
      // Same id as the outage toast, so it updates in place: clear what the outage set.
      if (this.#lost) toast.success('Reconnected to the IO server', { id: 'io-link', description: undefined, duration: 4000 });
      this.#lost = false;
      this.connected = true;
      // State is retained, so subscribing IS the snapshot — no separate
      // "give me everything" round trip, and a page loaded an hour after the
      // last change still renders the truth.
      c.subscribe([`${base}/state/#`, `${base}/status`, `${base}/error`]);
      for (const tree of this.#trees.keys()) c.subscribe(`${base}/${tree}/#`);
      this.#changed();
    });
    c.on('close', () => {
      // One toast for the outage, updated in place on reconnect, not one per retry.
      if (this.connected) {
        this.#lost = true;
        toast.error('Lost the connection to the IO server', { id: 'io-link', description: 'reconnecting…', duration: Infinity });
      }
      this.connected = false;
      this.#changed();
    });
    c.on('error', (e) => {
      this.lastError = String(e?.message ?? e);
      toastError(e, 'IO server', 'io-error');
      this.#changed();
    });

    c.on('message', (topic, payload) => {
      const body = payload.toString();
      for (const [tree, fns] of this.#trees) {
        const pre = `${base}/${tree}/`;
        if (topic.startsWith(pre)) {
          fns.forEach((f) => f(topic.slice(pre.length), body));
          return;
        }
      }
      if (topic === `${base}/error`) {
        try { this.lastError = JSON.parse(body).message ?? body; } catch { this.lastError = body; }
        toastError(this.lastError, 'IO server');
        this.#changed();
        return;
      }
      const state = topic.startsWith(`${base}/state/`) && topic.slice(base.length + 7);
      if (state) {
        this.#apply(state, decode(body));
        this.#changed();
        return;
      }
      const ev = topic.startsWith(`${base}/event/`) && topic.slice(base.length + 7);
      if (ev) {
        let data: any = body;
        try { data = JSON.parse(body); } catch { /* not json */ }
        this.#onEvent.forEach((f) => f(ev, data));
      }
    });
  }

  /** Events are opt-in. Subscribing every open page to a chatty serial port's
   *  byte stream would be a waste; state is small and always wanted. */
  subscribeEvents(...topics: string[]) {
    const full = topics.map((t) => `${this.base}/event/${t}`);
    this.#c?.subscribe(full);
    return () => this.#c?.unsubscribe(full);
  }

  /** Follow `<base>/<tree>/#`. Retained topics arrive at once, so the first
   *  messages are the snapshot; `fn` gets the topic after `<base>/<tree>/` and
   *  the raw payload (empty when a retained topic is cleared). */
  subscribeTree(tree: string, fn: (tail: string, body: string) => void) {
    let fns = this.#trees.get(tree);
    if (!fns) {
      this.#trees.set(tree, (fns = new Set()));
      if (this.#c?.connected) this.#c.subscribe(`${this.base}/${tree}/#`);
    }
    fns.add(fn);
    return () => fns!.delete(fn);
  }
  /** Publish `<base>/<tree>/<tail>`: a request in another program's own format. */
  publishTree(tree: string, tail: string, body: string) {
    if (!this.#c?.connected) throw new Error('not connected to the box');
    this.#c.publish(`${this.base}/${tree}/${tail}`, body);
  }

  #publish(tail: string, body: string) {
    if (!this.#c?.connected) throw new Error('not connected to the IO server');
    this.lastError = null;
    this.#c.publish(`${this.base}/cmd/${tail}`, body);
  }

  // Commands. Fire-and-forget by design: the answer is not a return value, it
  // is the retained state topic changing — which every other open page sees too.
  relaySet = (i: number, on: boolean) => this.#publish(`relay/${panel(i)}/set`, on ? 'ON' : 'OFF');
  relayToggle = (i: number) => this.#publish(`relay/${panel(i)}/set`, 'TOGGLE');
  /** `null` targets the front blaster, which is not a jack and has no number.
   *  A rear jack is addressed by the number printed on the case. */
  sendIr = (port: number | null, pronto: string) =>
    this.#publish(`ir/${port === null ? 'front' : panel(port)}/send`, pronto);
  /** LEDs are addressed by NAME, not index — they are not a numbered row on
   *  the panel, and their names come from the kernel. */
  setLed = (slug: string, on: boolean | number) =>
    this.#publish(`led/${slug}/set`, typeof on === 'number' ? String(Math.round(on)) : on ? 'ON' : 'OFF');
  setBaud = (i: number, baud: number) => this.#publish(`serial/${panel(i)}/baud`, String(baud));
  serialWrite = (i: number, data: string) => this.#publish(`serial/${panel(i)}/write`, data);
  /** Point the network receivers at an ALSA output. `id` is a device string like
   *  `hw:DSP`; they apply it on their next restart. */
  setAudioOutput = (id: string) => this.#publish('audio/output', id);
  /** Output volume, 0..100. Clamped and read back by iod. */
  setAudioVolume = (percent: number) =>
    this.#publish('audio/volume', String(Math.max(0, Math.min(100, Math.round(percent)))));
  /** An output's level, 0..100 (boards with named outputs). */
  setAudioLevel = (output: string, percent: number) =>
    this.#publish(`audio/level/${output}`, String(Math.max(0, Math.min(100, Math.round(percent)))));
  /** Play an announcement over an output's music, which ducks under it:
   *  `chime`, an http(s) URL or an absolute path to a WAV on the box. */
  announce = (output: string, source = 'chime') => this.#publish(`audio/announce/${output}`, source);
  /** Trigger an input on or off: while on it plays to its default routes. */
  setInput = (input: string, on: boolean) => this.#publish(`audio/input/${input}`, on ? 'ON' : 'OFF');
  /** One of an output's tone knobs (its map entry's `tone`), in the knob's unit. */
  setTone = (output: string, knob: string, value: number) =>
    this.#publish(`audio/${knob}/${output}`, String(Math.round(value)));
  /** The library player: play|pause|toggle|stop|next|previous|seek <s>|clear|
   *  add <uri>|replace <uri>|random ON/OFF|repeat ON/OFF|update. */
  library = (verb: string, arg = '') => this.#publish(`audio/library/${verb}`, arg);
  /** Fan: a percent holds it there, 'auto' hands it back to the curve. */
  setFan = (v: number | 'auto') =>
    this.#publish('health/fan', v === 'auto' ? 'auto' : String(Math.max(0, Math.min(100, Math.round(v)))));
  /** Return to stock. One-way; iod acts only on the literal "confirm". */
  restoreStock = () => this.#publish('system/restore', 'confirm');
  /** Switch port admin up/down — a LIVE toggle (not persisted; the persistent
   *  one is PUT /switch/api/switch/config). switchd re-reads the port after. */
  setSwitchPort = (name: string, up: boolean) =>
    this.#publish(`switch/port/${name}`, up ? 'up' : 'down');
  /** Software updates: check the channel now, install what it found (download,
   *  install, reboot), or switch channel (stable | dev; checks at once). */
  updateCheck = () => this.#publish('system/update/check', '');
  updateInstall = () => this.#publish('system/update/install', '');
  updateChannel = (c: 'stable' | 'dev') => this.#publish('system/update/channel', c);
  /** Unshare and unmount a volume so its drive can be pulled. */
  ejectVolume = (id: string) => this.#publish(`storage/eject/${id}`, '');

  /** Nested-set `relay/1` → state.relay['1']. */
  #apply(path: string, value: unknown) {
    const parts = path.split('/');
    let cur: any = this.state;
    for (const p of parts.slice(0, -1)) cur = cur[p] ??= {};
    cur[parts[parts.length - 1]] = value;
  }
  #changed() {
    // Replace the object so React sees a new reference.
    this.state = { ...this.state };
    this.#onChange.forEach((f) => f());
  }
}

export const io = new Io();

/** The terminal socket: raw bytes, because a console is a byte stream with
 *  backpressure and scrollback, none of which pub/sub does well. It attaches to
 *  the shared session iod reports on, so every viewer sees the same stream. */
export const serialSocket = (index: number) =>
  new WebSocket(auth(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/iod/ws/serial/${panel(index)}`));
