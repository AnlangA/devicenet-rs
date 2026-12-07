# CT31.4-DN Group 2 Only & EMFC (`0x27`) Conformance Catalog & Gap Matrix

**Authoritative Source:** Reverse-engineered and verified directly from `C:\ODVA\CT31.4_DeviceNetConform\DNetCT.exe` (CT31.4-DN), ODVA specifications (`Vol1_3.37.pdf`, `Vol3_1.16.pdf`, `DeviceNet_PCTS.pdf`, `CIP_PCTS.pdf`, `DeviceNet Protocol Test Procedure.pdf`, `CIP Conformance Test Software User Manual.pdf`, `DeviceNetReleaseNotes.pdf`), local logs/configs (`dpo.dat`, `GT-1000-D.{stc,log}`, `GT-2000-D.{stc,log}`, `GT-2000-D-0X27.{stc,log}`, `164J204-RA-GP200_EDS_v1_2 (2).eds`), and live repositories (`e:\workspace\devicenet-rs` and `e:\workspace\bd_h06_firmware`).

**Machine-Readable Twin:** [`docs/ct31_4_emfc_catalog.json`](ct31_4_emfc_catalog.json)  
**Reproducible Verification Script:** [`scripts/verify_ct31_4_catalog.py`](../scripts/verify_ct31_4_catalog.py)

---

## 1. Provenance, Environment & Methodology

### 1.1 Binary & Specification Provenance (Direct Observation)

| Artifact | Verified Metadata / Version | Role |
|---|---|---|
| `C:\ODVA\CT31.4_DeviceNetConform\DNetCT.exe` | PE32 (x86, Machine `0x014c`), `ImageBase = 0x00400000`, `TimeDateStamp = 0x68fb7778` (Oct 24 2025), SHA-256 `5446C9AC3858661613ED9E8C2B19AD74E9596F160ACF942D97274269111BFDFA` | Authoritative ODVA conformance executable |
| PE Sections (`.text`, `.rdata`, `.data`) | `.text` VA `0x00401000` (RVA `0x00001000`, VSize `0x0038862c`); `.rdata` VA `0x0078a000` (RVA `0x0038a000`, VSize `0x000da070`); `.data` VA `0x00865000` (RVA `0x00465000`, VSize `0x000201c8`) | Address translation (`VA = 0x00400000 + RVA`) |
| `D:\协议文件\devicenet\Vol1_3.37.pdf` | CIP Networks Library Vol 1, Edition 3.37 | Local CIP reference (§2-4, §3-4, §5A-2/3/5, §5A-35..39, §6-29, §6-39) |
| `D:\协议文件\devicenet\Vol3_1.16.pdf` | CIP Networks Library Vol 3, Edition 1.16 | DeviceNet adaptation (§2-2..2-9, §3-5..3-16, §5-4, §6-2, Ch. 7 EDS) |
| `C:\ODVA\CT31.4_DeviceNetConform\DeviceNet_PCTS.pdf` | PUB00167, Revision CT-31.4 | DeviceNet adaptation conformance specification |
| `C:\ODVA\CT31.4_DeviceNetConform\CIP_PCTS.pdf` | PUB00166R27 | CIP object & service conformance specification (§4.1–4.4, §4.29, §4.33–4.37) |
| `C:\ODVA\CT31.4_DeviceNetConform\DeviceNet Protocol Test Procedure.pdf` | PUB00019 v2.7 | 5-run test matrix (Table 8.1), network power cycle (§6.3.3), switch test (§6.3.4) |
| `C:\ODVA\CT31.4_DeviceNetConform\CIP Conformance Test Software User Manual.pdf` | PUB00182R8 | Physical/Comm/Object STC dialogs (pp.51–54) & CLI `.cfg` syntax (pp.99–108) |
| `C:\ODVA\CT31.4_DeviceNetConform\DeviceNetReleaseNotes.pdf` | CT30 – CT31.4 (Oct 2025) | Edition deltas & rule updates |
| `C:\ODVA\CT31.4_DeviceNetConform\dpo.dat` | DPO-REV `1.23` | Profile `039` (`Enhanced Mass Flow Controller`) mandatory/optional class matrix |
| `GT-1000-D.{stc,log}`, `GT-2000-D.{stc,log}`, `GT-2000-D-0X27.{stc,log}` | Existing company CT31.4-DN runs (`0x1A` & `0x27` single-object / partial runs) | Wire-level replay evidence (`1000 ms` DupMAC, frag ACK, UCMM fallback, `0x32` log) |
| `D:\协议文件\devicenet\164J204-RA-GP200_EDS_v1_2 (2).eds` | Brooks GP200 EDS v1.2 (`ProdType = 39`, `PollInfo = 0x0001, 15, 1`) | Vendor EMFC assembly & EDS reference (note `Input16` comment typo `"22"` vs path `0x17`=23) |

### 1.2 Vol 1 Ed. 3.37 (Local) vs Ed. 3.38 (CT31.4-DN) Deltas (Direct Observation)

`DNetCT.exe` logs declare `"Testware updated from CIP Specifications: Vol 1, Ed 3.38; DeviceNet Vol 3, Ed 1.16"`. Verified specification deltas impacting EMFC/DeviceNet:

1. **Service Code `> 0x7F` Silent Drop (CT31.4, Oct 2025):** `DeviceNetReleaseNotes.pdf` p.1 and `CIP_PCTS.pdf` p.6 require DUTs to drop explicit service requests with service code `> 0x7F` (`0x80..0xFF`) with **no reply (`0x7FF`)**. Disassembly at `DNetCT.exe` RVA `0x099ef7` (VA `0x007af060`) prints: `"DUT shall drop a service request larger than 0x7F with no reply. The error can be waived until April 2026."`
2. **Identity Type 0 Reset on Non-Instance-1 (CT31.3, Oct 2024):** `DeviceNetReleaseNotes.pdf` p.1 removed the check forbidding Type 0 Reset on Identity instances `> 1` from resetting the whole device (Vol 1 change since Ed. 3.30).
3. **Legacy Vol 1 Numbering in `DNetCT.exe` Strings:** `CSDSObjTest` (`0x0c700c`) emits `[Vol 1, 6-42.9.1, Table 6-42.10]` for EMFC exception detail; in `Vol1_3.37.pdf` this is §6-39 (`Table 6-39.10`).

### 1.3 Direct Observation vs. Inference Convention

Per `e:\workspace\devicenet-rs\AGENTS.md`:
- **Direct Observation:** Exact PE RVAs/VAs, Capstone 5.0.7 x86 instructions, `.rdata` string literals, `.stc`/`.log`/`dpo.dat`/`.eds` contents, PDF clauses, and exact `file:line` snippets read from `devicenet-rs` and `bd_h06_firmware`.
- **Inference:** Semantic naming of virtual table slots (`vtable[15]` Setup, `vtable[19]` InvalidValueTest, `vtable[20]` ObjectTest, `vtable[21]` StateConflictTest) deduced from shared `CCommonObjTest::Run` (`0x096670`) dispatch patterns, and architectural recommendations bridging gaps across milestones. Every catalog entry below explicitly separates Direct Observation from Inference.

---

## 2. Shared `DNetCT.exe` Frame Builders, Dispatch & Vtable Index

### 2.1 CAN Frame Builders & Globals (Direct Observation)

- **Globals (`.data`):** `[0x87b9ae]` = DUT MAC ID; `[0x87b9af]` = Host MAC ID; `[0x87c87c]` = Conformance Mode flag (`1`=Conformance, `0`=Developer); `[0x87c884]` = DUT MacID config byte; `[0x87c780]` = Command Line Mode flag; `[0x86db14]` = `>0x7F` drop enforcement flag on Class `0x01`.
- **CAN ID Builders (`Helpers_75400`):**
  - `0x075f00` (`VA 0x00475f00`): Group 1 CAN ID = `(msgid << 6) | mac` (Poll Resp `15 -> 0x3C0|mac`, Bit-Strobe `14 -> 0x380|mac`, COS `13 -> 0x340|mac`, Multicast `12 -> 0x300|mac`).
  - `0x075f20` (`VA 0x00475f20`): Group 2 CAN ID = `0x400 | (mac << 3) | msgid` (`0`=Bit-Strobe Cmd, `2`=Ack/COS, `3`=Slave Exp Resp, `4`=Master Exp Req, `5`=Master Poll Cmd, `6`=G2 Unconnected Port, `7`=Dup MAC).
  - `0x075f40` (`VA 0x00475f40`): Group 3 CAN ID = `0x600 | (msgid << 6) | mac` (`0x780|src` UCMM Open/Close).
  - `0x075420` (`VA 0x00475420`) / `0x075810` (`VA 0x00475810`): Group 2 Allocate (`0x4B`, Class `0x03`, Inst `0x01`, `[choice, alloc_mac]`) and Release (`0x4C`) on `MsgID 6`.
  - `0x0755d0` (`VA 0x004755d0`) / `0x075640` (`VA 0x00475640`): Dup MAC Req (`hdr = src_mac`, `bit7=0`) and Rsp (`hdr = src_mac | 0x80`, `bit7=1`), 7 bytes `[hdr, vid_lo, vid_hi, sn0..sn3]` on `MsgID 7`.
  - `0x0756d0`/`0x075710`/`0x075770`: Group 4 Offline Connection Set (`0x7EC`/`0x7ED`).
  - `0x075b80` (`SendRunIO`), `0x075b00` (`SendIdleIO`), `0x075cf0` (`SendExplicit`, rejects 16-bit attrs at `0x075d22`, max `0x400` bytes).
- **Shared Object Test Runner (`CCommonObjTest::Run`, RVA `0x096670`, VA `0x00496670`):**
  - Invokes `vtable[11]` (init), `vtable[13]` (find instance; logs Win32 `RT_STRING` resource ID `0x9c9a` `'Instance Id 1 is required'` at `0x096715` if Inst 1 required — not an RVA), `vtable[16]`, `0x092130` (`Get_Attribute_All`), `0x096c00` (`Get_Attribute_Single`), `0x08f940` (`Set_Attribute_All/Single`), `vtable[17]`, `0x099d50` (`UnusedServices`), `vtable[19]`, `vtable[20]`, and `vtable[18]` across services `0x4B..0x63`.

### 2.2 Complete 18-Class Vtable & Landmark Index (Direct Observation)

| # | Class | Category | Vtable RVA | Vtable VA | `vtable[1]` | `vtable[3]` (`Run`) | Key Slots (`[15]/[19]/[20]/[21]`) |
|---|---|---|---|---|---|---|---|
| 1 | `CDupMacTest` | Adaptation | `0x39cc00` | `0x0079cc00` | `0x056d10` | `0x0586f0` | `[15]=0x094d60` |
| 2 | `CXprtLyrTest` | Transport | `0x3c3734` | `0x007c3734` | `0x0ff8f0` | `0x101800` | `[15]=0x101010` |
| 3 | `CG2SrvrTest` | Adaptation | `0x39f634` | `0x0079f634` | `0x0618c0` | `0x061a20` | `[15]=0x061a10` |
| 4 | `CUCMMTest` | Adaptation | `0x3c313c` | `0x007c313c` | `0x0fd520` | `0x0fe610` | `[15]=0x0fe5f0` |
| 5 | `CProfileTest` | Profile | `0x3b57c4` | `0x007b57c4` | `0x0ae910` | `0x0aedb0` | `[15]=0x094d60` |
| 6 | `CIdObjTest` | Base (`0x01`) | `0x39fa34` | `0x0079fa34` | `0x062de0` | `0x096670` | `[5]=0x0639e0, [7]=0x064080, [15]=0x065070, [18]=0x065d90, [19]=0x064560, [20]=0x062e20, [21]=0x0644f0` |
| 7 | `CMRObjTest` | Base (`0x02`) | `0x3acc20` | `0x007acc20` | `0x0746b0` | `0x096670` | `[15]=0x074dd0, [18]=0x074e40, [19]=0x074dc0` |
| 8 | `CDNObjTest` | Base (`0x03`) | `0x39a104` | `0x0079a104` | `0x04b480` | `0x096670` | `[15]=0x0501f0, [18]=0x052500, [19]=0x04f760, [20]=0x04bc70` |
| 9 | `CAsmObjTest` | Base (`0x04`) | `0x392428` | `0x00792428` | `0x01a530` | `0x01eac0` | `[7]=0x01c840, [15]=0x01e2f0, [19]=0x01d2d0, [20]=0x01a980, [21]=0x01c930` |
| 10 | `CCxnObjTest` | Base (`0x05`) | `0x399c50` | `0x00799c50` | `0x045500` | `0x048a70` | `[15]=0x048480, [19]=0x046660, [21]=0x045d20` |
| 11 | `CAckObjTest` | Base (`0x2B`) | `0x3900d4` | `0x007900d4` | `0x007d30` | `0x009e80` | `[15]=0x009b30, [19]=0x009060, [20]=0x008970, [21]=0x008e90` |
| 12 | `CSDSObjTest` | Semi (`0x30`) | `0x3b8638` | `0x007b8638` | `0x0c3a80` | `0x0c67a0` | `[15]=0x0c58b0, [19]=0x0c4e90, [20]=0x0c3c50` |
| 13 | `CSASObjTest` | Semi (`0x31`) | `0x3b8044` | `0x007b8044` | `0x0bfa40` | `0x0c1a90` | `[15]=0x0c1930, [19]=0x0c0000, [20]=0x0bfdd0` |
| 14 | `CSAAObjTest` | Semi (`0x32`) | `0x3b74b4` | `0x007b74b4` | `0x0b9580` | `0x0ba0b0` | `[15]=0x0b99f0, [19]=0x0b98a0, [20]=0x0b95c0, [21]=0x0b9870` |
| 15 | `CSSCObjTest` | Semi (`0x33`) | `0x3ba2e8` | `0x007ba2e8` | `0x0d4e60` | `0x0d6910` | `[15]=0x0d6790, [19]=0x0d51b0, [20]=0x0d4ea0, [21]=0x0d5170` |
| 16 | `CSGCObjTest` | Semi (`0x34`) | `0x3ba04c` | `0x007ba04c` | `0x0d3930` | `0x0d4020` | `[15]=0x0d3be0, [19]=0x0d3bd0, [20]=0x0d3970` |
| 17 | `CStcData` | Config | `0x3babec` | `0x007babec` | `0x0dc610` | — | Relation validator `0x0e43e0..0x0e44d7` (`ret` at `0x0e44d7`, Attr 27+30 guard `0x0e444d`/`0x0e4453`); `'|'` check `0x0e44e0..0x0e4517` |
| 18 | `CRunTestsCfg` | Config/CLI | `0x3b6a84` | `0x007b6a84` | `0x0b6320` | — | `MacID=63` guard `0x0b7c6a`; CLI `.cfg` `0x03b0a0..0x03b55f` & `0x03b570..0x03be9c` (key loop `0x03b6a9..0x03bd77`) |

---

## 3. Complete CT31.4-DN Group 2 Only & EMFC (`0x27`) Test Catalog

### 3.1 `CDupMacTest` (Duplicate MAC ID & OCS)

- **`DUPMAC-01` — Startup 2x 1000 ms Duplicate MAC Check**
  - **VA / RVA:** `0x004586f0` / `0x0586f0` (vtable `0x39cc00`)
  - **Trigger & Prerequisites:** Power-up, Reset, or MAC change; Conformance Mode requires `MacID != 63`.
  - **CAN Frames & Timing:** DUT transmits `0x400|(dut_mac<<3)|7` (`[0x00, vid_lo, vid_hi, sn0..sn3]`) twice, separated by `1000 ms`, then waits `1000 ms` before entering `Online`.
  - **Spec / Log:** Vol 3 Ed. 1.16 §2-3.1, Fig. 2-3.1; `DeviceNet_PCTS` §2.0.1 pp.8–11; `GT-1000-D.log` L69–75 (`00 15 07 74 01 be 41`).
  - **Observation vs Inference:** Direct observation of `0x0755d0`, `1000 ms` timer, and log traces.

- **`DUPMAC-02` — Silence in Waiting & Communication Faulted States (Tests 2, 3, 6, 9, 10, 11)**
  - **VA / RVA:** `0x004586f0` / `0x0586f0` (`0x2AF8` = `11,000 ms` check)
  - **Trigger & Prerequisites:** Host injects UCMM (`0x780|src`) and Group 2 `MsgID 6` (`0x400|(dut_mac<<3)|6`) probes during `Waiting` or after a `bit7=1` DupMAC collision forces `Communication Faulted`.
  - **CAN Frames & Timing:** Expects `0x7FF` (no explicit/allocate reply) throughout `Waiting` and for `11,000 ms` (`0x2AF8`) in `Communication Faulted`.
  - **Spec / Log:** Vol 3 Ed. 1.16 §2-3.2; `DeviceNet_PCTS` §2.0.1.
  - **Observation vs Inference:** Direct observation.

- **`DUPMAC-03` — Test 5 Duplicate MAC Defense & Identity Match**
  - **VA / RVA:** `0x004579c3` / `0x0579c3`
  - **Trigger & Prerequisites:** DUT is `Online`/`Connected`; host sends DupMAC Req (`bit7=0`) on `dut_mac` and on non-own MACs.
  - **CAN Frames & Timing:** Own MAC: DUT replies immediately on `0x400|(dut_mac<<3)|7` with `[0x80|dut_mac, vid_lo, vid_hi, sn0..sn3]`, where `VID == 0x01/1/1` and `Serial == 0x01/1/6`. Non-own MACs: silent (`0x7FF`).
  - **Spec / Log:** Vol 3 Ed. 1.16 §2-3.1; `DeviceNet_PCTS` §2.0.1.
  - **Observation vs Inference:** Direct observation (`0x0579c3` & `0x0579f7` `.rdata` checks).

- **`DUPMAC-04` — Test 6.1 Network Power Cycle Re-Entry**
  - **VA / RVA:** `0x00457de4` / `0x057de4` (prompt `0x0582d0`)
  - **Trigger & Prerequisites:** Conformance Mode prompts `"Hit OK then Cycle DUT network power."` (V+ only, NOT auxiliary power per `Protocol Test Proc` §6.3.3). Host sends DupMAC collision while DUT is in `Waiting`.
  - **CAN Frames & Timing:** Host injects `0x400|(dut_mac<<3)|7` `[0x80|src, ...]` during `2 x 1000 ms` window -> DUT must fault and drop EM (`0x7FF`).
  - **Spec / Log:** Vol 3 Ed. 1.16 §2-3.1; `DeviceNet_PCTS` §2.0.1 (CT-29); `Protocol Test Proc` §6.3.3 pp.19–20.
  - **Observation vs Inference:** Direct observation.

- **`DUPMAC-05` — Test 7 Bus-Off Retry & OCS Tests 12..17**
  - **VA / RVA:** `0x00456d50` / `0x056d50` (`0x057720`, `0x0583a0`, `0x058500`, `0x056f10`)
  - **Trigger & Prerequisites:** Test 7 withholds CAN ACK on DupMAC Req; Tests 12..17 probe Group 4 `0x7EC`/`0x7ED` if STC `Net Behavi` enables Offline Connection Set (OCS).
  - **CAN Frames & Timing:** DUT retries DupMAC until ACKed; OCS frames on `0x7EC`/`0x7ED` only if supported.
  - **Spec / Log:** Vol 3 Ed. 1.16 §2-3, §3-16; `DeviceNet_PCTS` §2.0.1.
  - **Observation vs Inference:** Direct observation of OCS builders `0x0756d0..0x075770`; inference that Group 2 Only EMFC omits OCS unless software-settable MAC is declared per `Protocol Test Proc` §5.3 Table 5.3.

### 3.2 `CXprtLyrTest` (Transport Layer: Fragmentation & `>0x7F` Drop)

- **`XPRT-01` — CT31.4 `>0x7F` Explicit Service Silent Drop**
  - **VA / RVA:** `0x00499e98` / `0x099e98` (inside `CCommonObjTest::UnusedServices` `0x099d50..0x09a003`; waiver VA `0x007af060`)
  - **Trigger & Prerequisites:** Executed on Class `0x01` Inst `1` (`[0x86db14]=1`), looping services `0x80..0xFF` (after testing `0x64..0x7F` for `0x08`).
  - **CAN Frames & Timing:** Request `0x400|(dut_mac<<3)|4` `[src, 0x80..0xFF, 0x01, 0x01]` -> Expected `0x7FF` (no reply). Any reply logs `"DUT shall drop a service request larger than 0x7F with no reply. The error can be waived until April 2026."`
  - **Spec / Log:** Vol 1 Ed. 3.38 (`DeviceNetReleaseNotes.pdf` p.1); `CIP_PCTS` p.6.
  - **Observation vs Inference:** Direct observation.

- **`XPRT-02` — Fragmented Explicit Production & Bad ACK Retransmission (Tests 1..14)**
  - **VA / RVA:** `0x005012e0` / `0x1012e0` (calls `0x101960` at `0x101441` & `0x10146D`, Ack Timer `0x101f20`)
  - **Trigger & Prerequisites:** STC `Frag Impl` Explicit Frag = Yes, Ack Timeout = `1000 ms`. Reads long attribute (e.g., `0x01/1/7`).
  - **CAN Frames & Timing:** Host sends `0x400|(mac<<3)|4` `[01 0E 01 01 07]`; DUT sends frag 0 `[81 00 8E ...]`. Host sends bad-count ACK `0x400|(mac<<3)|4` `[81 C3 00]` (`0x101441`), waits `1010 ms`, DUT retransmits frag 0; Host sends `[81 C0 00]` (`0x10146D`), DUT sends frag 1 `[81 41 ...]`. ACK with status `0x01`/`0x0F` aborts TX.
  - **Spec / Log:** Vol 3 Ed. 1.16 §2-9.3, Table 2-9.5; `DeviceNet_PCTS` §2.0.2 pp.13–20; `GT-2000-D.log` L62–99.
  - **Observation vs Inference:** Direct observation (disassembled + `AGENTS.md` angr verification).

- **`XPRT-03` — Fragmented Explicit Consumption, Sequence & Overflow (Tests 15..28.2)**
  - **VA / RVA:** `0x004ffed0` / `0x0ffed0` (Overflow `0x1010b0`)
  - **Trigger & Prerequisites:** Host injects invalid 1st-frag types (middle `0x40` / final `0x80`), non-zero 1st-frag count, duplicate middle/final fragments, interrupting unfragmented frame, and oversized payload `> EXP_CAP`.
  - **CAN Frames & Timing:** Invalid 1st/sequence/interrupting -> `0x7FF`; valid/duplicate fragment -> ACK `[80|src, C0|cnt, 00]`; overflow -> `[80|src, C0|cnt, 01]` (`Too_Much_Data`).
  - **Spec / Log:** Vol 3 Ed. 1.16 §2-9.3, Table 2-9.6; `DeviceNet_PCTS` §2.0.2; `ReleaseNotes` CT31.2 p.1.
  - **Observation vs Inference:** Direct observation (`GT-2000-D.log` L178–215 shows real legacy failures on stale/interrupting fragments).

- **`XPRT-04` — Fragmented I/O Production & Consumption (Tests 31..39)**
  - **VA / RVA:** `0x00500d60` / `0x100d60`
  - **Trigger & Prerequisites:** Poll / I/O connection with `Produced_size > 8` (e.g., EMFC Assembly `18` = 14B, `23` = 13B). Exercises single/multi-frag, `0x3F` count, explicit ACK during I/O, 0-byte Idle I/O, and Too Much I/O.
  - **CAN Frames & Timing:** Poll Cmd `MsgID 5` -> Poll Resp `0x3C0|mac` `[00..7B], [41..], [82..]`; Too Much I/O -> `0x7FF` (silent drop).
  - **Spec / Log:** Vol 3 Ed. 1.16 §2-9.2; `DeviceNet_PCTS` §2.0.2 pp.18–20.
  - **Observation vs Inference:** Direct observation.

### 3.3 `CG2SrvrTest` (Group 2 Server)

- **`G2SRVR-01` — Ignore/Respond I/O (Tests 1–2) & Concurrent EM + Poll (CT31.3 Test 3)**
  - **VA / RVA:** `0x00461c70` / `0x061c70` (Test 3 concurrency entry; `CG2SrvrTest::Run` at `0x00461a20` / `0x061a20`, string `0x061bf5`)
  - **Trigger & Prerequisites:** STC `MsgGrp Imp = Group 2 Only Server`. Test 1 probes I/O before allocation; Test 2 runs 10x Run/Run/Idle; Test 3 allocates Explicit (`1`) + Poll (`2`) both separately (`arg=0`) and combined (`arg=1`), sets Poll `EPR = 0x64` (`100 ms`), reads `0x05/2/8` (`Consumed_connection_size`), then loops 10x sending Run Poll (`MsgID 5`) + `GAS(0x01/1/1)` & `GAS(0x01/1/2)` (`MsgID 4`) + `sleep(200 ms)` + Run Poll; finally tests closing Explicit via Connected Explicit vs `MsgID 6`.
  - **CAN Frames & Timing:** Both connections remain active without frame drops or buffer corruption; Poll release after parent Explicit close accepts `0x7FF`.
  - **Spec / Log:** Vol 3 Ed. 1.16 §3-5, §3-11, §3-14, §3-15; `DeviceNet_PCTS` §2.0.5 pp.23–24; `ReleaseNotes` CT31.3 p.1; `GT-2000-D.log` L469–804.
  - **Observation vs Inference:** Direct observation.

### 3.4 `CUCMMTest` (Group 3 Probe & Group 2 Only Fallback)

- **`UCMM-01` — Group 3 UCMM Open Probe & Group 2 Only Fallback**
  - **VA / RVA:** `0x00494fc0` / `0x094fc0` (`CUCMMTest::Run` `0x0fe610`)
  - **Trigger & Prerequisites:** Executed at session start to detect UCMM vs Group 2 Only. For UCMM devices, tests Ping (`0xF` -> `94 20 01`), Formats `0..3`, MsgId bounds, and `>0x7F` (`0x7FF`/`0x08`/`0x20`). For Group 2 Only (`h06`), UCMM test is skipped after probe times out.
  - **CAN Frames & Timing:** Host sends `0x780|src_mac` `[dut_mac, 0x4B, format, 0x30]` twice at `1000 ms` intervals. Group 2 Only DUT MUST ignore (`0x7FF`); DNetCT logs `"No UCMM, Trying Predefined M/S Connection Set"` and falls back to `0x400|(dut_mac<<3)|6` `[src_mac, 0x4B, 0x03, 0x01, choice, src_mac]`.
  - **Spec / Log:** Vol 3 Ed. 1.16 §2-7.2, Table 2-7.4, §3-3; `DeviceNet_PCTS` §2.0.6 pp.25–27; `GT-1000-D.log` L37–45; `GT-2000-D.log` L159–166.
  - **Observation vs Inference:** Direct observation.

### 3.5 `CProfileTest` (EMFC `0x27` Profile Discovery)

- **`PROF-01` — EMFC (`0x27`) Class Scan & Prohibited Class Rejection**
  - **VA / RVA:** `0x004aedb0` / `0x0aedb0` (prohibited checks `0x0ae950..0x0aea2b`)
  - **Trigger & Prerequisites:** Enabled when `TEST PROFILE = YES` (`500K2` Conformance run). Scans `class_id = 0..0xFF` (or `0xFFFF`) with `GAS(class, 1, 0)`, `GAS(class, 1, 1)`, and up to 50 random attributes `0..0xFF`.
  - **CAN Frames & Timing:** Any `GAS` returning success (`0x8E`) or CIP error NOT in `{0x00, 0x05, 0x16, 0xFF}` marks class present. Mandatory EMFC (`dpo.dat` line 42) classes: `0x01`, `0x02`, `0x04`, `0x30`, `0x31`, `0x32`, `0x33`, `0x34` (+ DeviceNet `0x03`, `0x05`). Prohibited in Group 2 Only EMFC: `0x06` Connection Manager (`0x0ae9b6`), `0x2E` Selection (`0x0ae984`), `{0x12, 0x1F, 0x22, 0x38, 0x41}` (`0x0ae95a`).
  - **Spec / Log:** Vol 1 Ed. 3.37 §6-39; `dpo.dat` line 42; Vol 3 §6-2.
  - **Observation vs Inference:** Direct observation.

### 3.6 `CIdObjTest` (Identity `0x01`)

- **`ID-01` — Identity Class 0, Inst 1 Attrs `1..7`, `GAA`, `Find_Next` & Unused Services**
  - **VA / RVA:** `0x00464080` / `0x064080` (`0x062de0..0x065e00`)
  - **Trigger & Prerequisites:** Standard object test on Class `0x01` Inst `0` and `1`.
  - **CAN Frames & Timing:** Verifies `Attr 1` VID (`0x0715`), `Attr 2` Device Type (`0x0027` EMFC, `!=0`), `Attr 3` Product Code, `Attr 4` Revision (`MajRev 1..=127`), `Attr 5` Status (no reserved extended bits at `0x063a14`), `Attr 6` Serial (`!=0 && !=0xFFFFFFFF`), `Attr 7` Product Name; exact `GAA` byte layout; `Find_Next`; `Get_Member` if `STRINGI` (`0x065181`).
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-2.2..2.4; `CIP_PCTS` §4.0.1 p.30, §4.1 pp.31–38.
  - **Observation vs Inference:** Direct observation.

- **`ID-02` — Identity Reset (`0/1/2`) & `< 3.3s` EM Stop After `0x85` TX Confirm**
  - **VA / RVA:** `0x00463370` / `0x063370` (`0x0651f0` Reset test)
  - **Trigger & Prerequisites:** `500K1` Developer Mode runs Type 1 Reset (`[0x05, 0x01, 0x01, 0x01]`); Conformance Mode runs Type 0 (`[0x00]`) and invalid Type 2 (`[0x02]`).
  - **CAN Frames & Timing:** DUT MUST transmit `[src, 0x85]` on wire first; host polls `GAS(0x01, 1, 1)` every `5 ms` (`0x076540`), requiring DUT to stop accepting EM within `< 3300 ms` (`0xCE4`) and re-run DupMAC. Unsupported Type 2 -> `0x20` (`Invalid_Parameter`) or `0x15` (`Too_Much_Data`). Type 1 restores NV defaults.
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-2.4; Vol 3 §5-3; `CIP_PCTS` §4.1; `Protocol Test Proc` Table 8.1 p.21; `GT-1000-D.log` L225.
  - **Observation vs Inference:** Direct observation.

### 3.7 `CMRObjTest` (Message Router `0x02`)

- **`MR-01` — `Object_List`, `Number_Available` & Exact `GAA` Length**
  - **VA / RVA:** `0x004746b0` / `0x0746b0` (`0x074dd0`, `0x074f46`, `0x0750b4`)
  - **Trigger & Prerequisites:** Executed via `0x86db20` table index `1` (`class_id = 2`).
  - **CAN Frames & Timing:** `GAS(0x02, 1, 1)` (`[count: u16, class_ids: u16*count]`), `GAS(0x02, 1, 2)`, and `GAA(0x02, 0/1)` must match STC object list with zero extra/missing bytes. `Multiple_Service_Packet` prints manual procedure note (`0x074e20`).
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-3; `CIP_PCTS` §4.2 pp.39–47.
  - **Observation vs Inference:** Direct observation.

### 3.8 `CDNObjTest` (DeviceNet `0x03`)

- **`DN-01` — Invalid Set Values (`5.1..5.3`) & Group 2 Unconnected Port Sweep (`5.4`)**
  - **VA / RVA:** `0x0044d590` / `0x04d590` (`5.1` `0x04fa88`, `5.2` `0x04ba70`, `5.3` `0x04b990`)
  - **Trigger & Prerequisites:** `5.1` sets `MacID=0x6F`, `5.2` sets `Baud=5`, `5.3` sets `BOI=2`; `5.4` sweeps `svc = 0x00..0xFF` on `MsgID 6` (`0x400|(dut_mac<<3)|6`, Class `3`, Inst `1`).
  - **CAN Frames & Timing:** `5.1..5.3` -> `0x09` (or `0x0E` if RO); `5.4` (Group 2 Only, skips `0x4B`/`0x4C`) -> `0x94 0x02 0x03` (`Resource_Unavailable`) for `<=0x7F` and `0x7FF` for `>0x7F`.
  - **Spec / Log:** Vol 3 Ed. 1.16 §3-5.2, §5-4; `DeviceNet_PCTS` §3.0 pp.28–44.
  - **Observation vs Inference:** Direct observation.

- **`DN-02` — Allocation/Release Errors & 10s Ownership Timeout (`6.4..6.21`)**
  - **VA / RVA:** `0x0044c119` / `0x04c119` (`6.21` `0x04d3e0`)
  - **Trigger & Prerequisites:** `6.5` `choice=0`, `6.9/6.10` unsupported choice, re-allocation by same/alternate master, `6.18` Poll after COS companion, `6.21` Explicit connection timeout ownership release.
  - **CAN Frames & Timing:** `choice=0` -> `94 09 02`; unsupported -> `94 02 02`; duplicate alloc -> `94 0B 02`; alt master -> `94 0C 01`; `6.18` -> `94 02 04`; `6.21` waits `10,000 ms` after Explicit timeout and verifies ownership released.
  - **Spec / Log:** Vol 3 Ed. 1.16 §3-5.2, §3-14, §5-4; `DeviceNet_PCTS` §3.0.
  - **Observation vs Inference:** Direct observation.

- **`DN-03` — Attrs `6..=9` Switch Test (`7.1`) & Network Status LED (`7.2`)**
  - **VA / RVA:** `0x00451770` / `0x051770` (STC rule `0x0502dd..0x05035e`, `>63` fault `0x051f35`; NS LED `0x052180`)
  - **Trigger & Prerequisites:** `500K3` Developer Mode Switch Test (`PC MAC != {0,21,42,63}` per `0x052116`). Cycles switches to `0, 21, 42, 63, >63` with `~5 s` settle / power cycle as prompted. `7.2` checks NS LED across 6 transitions (Off -> Flashing Green -> Solid Green -> Flashing Red -> Solid Red).
  - **CAN Frames & Timing:** Reads `GAS(0x03, 1, 6/7/8/9)`; `0x0502dd..0x05035e` mandates Attrs `6..=9` whenever switches can differ from online values; switch `>63` without SW-settable MAC MUST enter Communication Fault (solid red NS LED).
  - **Spec / Log:** Vol 3 Ed. 1.16 §5-4.2, Ch. 9 Table 9-2.2; `DeviceNet_PCTS` §3.0; `Protocol Test Proc` §6.3.4; `GT-1000-D.log` L48–132, L364–1291.
  - **Observation vs Inference:** Direct observation.

### 3.9 `CAsmObjTest` (Assembly `0x04`)

- **`ASM-01` — Class 0, Attr `3/4` Size Sync, EMFC Profile Map & Poll Default Path**
  - **VA / RVA:** `0x0041eac0` / `0x01eac0` (`0x01b2c0` profile verify switch `0x01b8bf` -> EMFC `case 18` `0x01bdaf..0x01bee0` & `0x01be41`; switch `0x01df1a` -> `case 14` `0x01dfc2..0x01e02b`; `0x01f033` `DevProfile=0x1A` gate for Poll `0x05/2/14` `0x01f065` & `0x05/2/16` `0x01f13d`/`0x01f146`)
  - **Trigger & Prerequisites:** STC `[<04a>]` (Input) & `[<04b>]` (Output) lists + `DevProfile = 39` (`0x27`, EMFC). Switch `0x01b8bf` (jump tables `0x01c800`/`0x01c7a8`) dispatches `DevProfile=0x27` to `case 18` (`0x01bdaf..0x01bee0`), and switch `0x01df1a` (`0x01e204`/`0x01e1c4`) dispatches `DevProfile=0x27` to `case 14` (`0x01dfc2..0x01e02b`), requiring `2, 14, 21, 23` always and `6, 7, 8, 18, 19, 20` in INT mode (`[esi+0x39c]==0`).
  - **CAN Frames & Timing:** Checks Class 0 `1..=3`, `Attr 4` Size == `len(Attr 3 Data)` (`0x01eb32..0x01ef7f`, `jmp 0x41efb0` at `0x01ef7f`), Variable Assembly Attr `1/2` RO (`0x14`), Input Assembly `SET` -> `0x0E`, and EMFC (`case 18`, `0x01bdaf..0x01bee0`) byte lengths (`2:3, 6:8, 7:2, 8:3, 14:5, 18:14, 19:4, 20:5, 21:7, 23:13`), checking `[ebp+ebx-0x2c]==0` at `0x01be41` which **explicitly allows Output `7, 8, 19, 20`** (and Input `2, 6, 14, 18, 21, 23`). Note: `0x01f05c..0x01f1c1` (`0x01f065` `push 0xe` -> `0x05/2/14` **`Produced_connection_path`** expecting `2` or `6`, warning `1, 3..5, 9..18`; `0x01f13d`/`0x01f146` `push 0x10` -> `0x05/2/16` **`Consumed_connection_path`** expecting `7`, warning `8, 19, 20`) is gated at `0x01f033` (`cmp word ptr [esi+0x36c], 0x1a`) so `DNetCT.exe` executes that check only for `DevProfile=0x1A` (`MFC`), while Input `2/6` & Output `7` remain recommended CIP Poll defaults.
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-5, §6-39.7..8; `CIP_PCTS` §4.3 pp.48–55.
  - **Observation vs Inference:** Direct observation. Note that `0x01c284` (`cmp ebx, 0xa; jbe`) belongs to `DevProfile=0x20 (32)` (`case 13 -> 0x01c238` via switch `0x01b8bf`), **not** `DevProfile=0x27 (39, EMFC)`; EMFC `case 18` (`0x01be41`) explicitly allows Output `19` and `20`.

### 3.10 `CCxnObjTest` (Connection `0x05`)

- **`CXN-01` — Connection Phases 1–3, EPR Round-Up, PIT<=EPR, WTA & Reset/Apply Gate**
  - **VA / RVA:** `0x00448a70` / `0x048a70` (Apply gate `0x046576`, Configuring `0x0461b0`, Established `0x046730`, WDT `0x045ba0`)
  - **Trigger & Prerequisites:** Phase 1 (EM Cxn `0x046a10`: `1.2` Apply, `1.6` `10 s` pre-consumption timer, `1.7` Deferred Delete), Phase 2 (I/O Cxn `0x0482e0`: `2.1..2.4` Non-Existent `0x16`, `2.6.1` PIT round, `2.8/2.9/2.17/2.18/2.21/2.27`), Phase 3 (Class `0x046090`).
  - **CAN Frames & Timing:** `EPR` (`Attr 9`) rounds **up** (`0x046367`); WDT fires at `4 * EPR`; `WTA` (`Attr 12`) valid `{0,1,2}` I/O, `{1,3}` EM (must reject outside `Configuring`); `PIT <= EPR` (enforced across both `Configuring` and `Established`, including when `SET(Attr 9)` lowers `EPR` below `PIT`); `0x046576` checks STC `Apply_Attributes` bit (`[edi+0x200]`): if `0`, `Apply(0x0D)` expects `0x08` (`Service_Not_Supported`).
  - **Spec / Log:** Vol 1 Ed. 3.37 §3-4; Vol 3 §3-5..3-13; `CIP_PCTS` §4.4 pp.56–73; `GT-2000-D.log` L424–445.
  - **Observation vs Inference:** Direct observation.

### 3.11 `CAckObjTest` (Acknowledge Handler `0x2B`)

- **`ACK-01` — `Ack_Timer` (`16 ms`), `Retry_Limit` & Invalid ACK Handling**
  - **VA / RVA:** `0x00409e80` / `0x009e80` (`Ack_Timer` check `0x007e2a..0x007e7a`, invalid ACK `0x009390`)
  - **Trigger & Prerequisites:** Executed only when COS/Cyclic Acknowledged (`0x10`/`0x20`) is declared in STC.
  - **CAN Frames & Timing:** Default `Attr 1` `Ack_Timer` = `16 ms` (rounded up); RO Attrs `3, 6, 7` -> `0x0E`; Ack on `0x400|(mac<<3)|2` with length `Consumed+1` is ignored and triggers retry after `Ack_Timer` up to `Retry_Limit`.
  - **Spec / Log:** Vol 1 Ed. 3.37 §5-31; `CIP_PCTS` §4.29 pp.232–240; `ReleaseNotes` CT31.3 p.1.
  - **Observation vs Inference:** Direct observation.

### 3.12 `CSDSObjTest` (`0x30` S-Device Supervisor)

- **`SDS-01` — EMFC `Device Type` (`"EMFC"`/`"EMFM"`), `"E54-0997"` & String Attrs `3..10`**
  - **VA / RVA:** `0x004c6623` / `0x0c6623` (Setup `0x0c58b0`, Strings `0x0c4080`)
  - **Trigger & Prerequisites:** `DevProfile = 0x27` (`39`), Instance `1` required.
  - **CAN Frames & Timing:** `GAS(0x30, 1, 3)` must return 5-byte length-prefixed `"EMFC"` or `"EMFM"`; `Attr 4` == `"E54-0997"`; Attrs `3..10` max lengths `[8, 8, 20, 20, 6, 6, 30, 50]` printable ASCII (`isprint` or `0xB0`); Attr `8` (Hardware Rev) MUST be read-only (`0x0E` on `SET`).
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-35.3, §6-39.9.1; `CIP_PCTS` §4.33 pp.257–269.
  - **Observation vs Inference:** Direct observation.

- **`SDS-02` — Supervisor Services (`0x05,0x06,0x07,0x4B,0x4C,0x4E`), EMFC Exception Detail & INT/REAL Mode Switch**
  - **VA / RVA:** `0x004c3c50` / `0x0c3c50` (`vtable[20]`: dispatches `0x0c6e30` Supervisor services `0x05/0x06/0x07/0x4B/0x4C`, `0x0c5020` Exception Detail incl. `0x0c6fd0`/`0x0c70d0`, `0x0c43c0` INT/REAL switch, `0x0c3fc0` SelfTesting poll) & `0x004c4e90` / `0x0c4e90` (`vtable[19]`: `Attrs 15/16 = 0xFE` & `0x4E` `Perform_Diagnostics` `TestID 1..127`)
  - **Trigger & Prerequisites:** Standard Supervisor FSM + `Perform_Diagnostics` loop `TestID = 1..0x7F` (`1..127`).
  - **CAN Frames & Timing:** `vtable[20]` (`0x0c3c50`) dispatches `0x0c6e30` (`0x05 Reset`, `0x06 Start`, `0x07 Stop`, `0x4B Abort`, `0x4C Recover`), `0x0c5020` (Exception Detail), and `0x0c43c0` (INT/REAL switch); `vtable[19]` (`0x0c4e90`) sets `Attrs 15/16 = 0xFE` (`-> 0x09`) and runs `0x4E Perform_Diagnostics` (`TestID 1..127 -> 0x20` or `0x03`). `Attr 12` bit `0x08 == 0`; `Attr 13`/`14` EMFC: Common=2B (`[0]&0xA0==0, [1]&0x82==0`), Device=2B (`Table 6-39.10`), Mfg<=1B. Polls `0x30/1/11` up to `5 x 2000 ms` during `SelfTesting (1)`.
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-35.4, §6-39 Table 6-39.10; `CIP_PCTS` §4.33.
  - **Observation vs Inference:** Direct observation (plus inference that `vtable[19]`/`[20]` map to InvalidValue and State/Service test phases).

### 3.13 `CSASObjTest` (`0x31` S-Analog Sensor)

- **`SAS-01` — Multi-Instance (`1..3`), Subclass `01`, Units & `Attr 35` (`UINT`)**
  - **VA / RVA:** `0x004c1930` / `0x0c1930` (Units `0x0bfb50`, `Attr 35` `0x0c1897`)
  - **Trigger & Prerequisites:** EMFC instances `1` (Flow, Subclass `01`, `Attr 99=1`), `2` (Pressure, `Attr 99=0`/unsupported), `3` (Temperature, `Attr 99=0`/unsupported).
  - **CAN Frames & Timing:** Unit checks: Inst 1 `{0x1001, 0x1400}`, Inst 2 `{0x1001, 0x1300}`, Inst 3 `{0x1001, 0x1200..0x1207}`; invalid `Attr 4` (`0x1020..0xFE20`) & `Attr 3` (`!=0xC3,0xCA`) -> `0x09`; `Attr 35` (`Calibration_Object_Instance`) validated as `UINT` (CIP type `6`, 2 bytes).
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-36, §6-39.9.2..3; `CIP_PCTS` §4.34 pp.270–281; `ReleaseNotes` CT31 p.2.
  - **Observation vs Inference:** Direct observation.

- **`SAS-02` — `Zero_Adjust` (`0x4B`) & `Gain_Adjust` (`0x4C`)**
  - **VA / RVA:** `0x004c29a0` / `0x0c29a0` (`vtable[19]` `0x0c0000`)
  - **Trigger & Prerequisites:** Invalid length test sends 5 bytes to `0x4B`/`0x4C`; functional test `0x0c29a0` sends `0x4B` with `0` bytes, then `0x4B` and `0x4C` with zero payload matching `Data_Type` (`2` bytes INT `0xC3`, `4` bytes REAL `0xCA`).
  - **CAN Frames & Timing:** Valid call MUST send explicit response (`0xCB`/`0xCC`) within explicit timeout; 5-byte payload -> `0x15` (`Too_Much_Data`).
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-36.4; `CIP_PCTS` §4.34.
  - **Observation vs Inference:** Direct observation.

### 3.14 `CSAAObjTest` (`0x32` S-Analog Actuator)

- **`SAA-01` — Invalid Values & State Conflict (`0x0C`)**
  - **VA / RVA:** `0x004b98a0` / `0x0b98a0` (`vtable[20]` `0x0b95c0`, `vtable[21]` `0x0b9870`)
  - **Trigger & Prerequisites:** Sets `0xFE` on `Attrs 8, 9`, `4..50` on `Attr 21`, `0x1020..0xFE20` on `Attr 4`; sets `Attrs 5, 6` (`Override`, `Value`) in conflicting state.
  - **CAN Frames & Timing:** Invalid values -> `0x09`; state conflict -> `0x0C` (`Object_State_Conflict`); `Data_Type` `0xC3`/`0xCA` validated.
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-37, §6-39.9.4; `CIP_PCTS` §4.35 pp.282–288; `GT-2000-D-0X27.log` L1–3230 (0 errors).
  - **Observation vs Inference:** Direct observation.

### 3.15 `CSSCObjTest` (`0x33` S-Single Stage Controller)

- **`SSC-01` — Attr `8/9` Network Prohibition, Attr `7` PV & `0x0C` State Conflict**
  - **VA / RVA:** `0x004d56c9` / `0x0d56c9` (`0x3ba3d8` STC rule; `0x0d51b0` `vtable[19]` InvalidValue; `0x0d4ea0` `vtable[20]` StateConflict)
  - **Trigger & Prerequisites:** STC `[<51a>]` MUST leave Attr `8` (`CV Data Type`) & Attr `9` (`Control Variable`) unsupported. `vtable[19]` (`0x0d51b0`) tests invalid writes on `Attrs 11, 12, 17, 3, 4` and (when `[esi+0x3f0]==1`) `Attr 96` (NOT `Attr 95`); `vtable[20]` (`0x0d4ea0`) sets `word [ebp-8] = 0x0803`, reading `0x30/1/11` and if `Executing (4)`, testing `0x0C` state conflict on BOTH **`Attr 3` AND `Attr 8`** (when supported in STC `[esi+0x1c0]`).
  - **CAN Frames & Timing:** `GAS(0x33, 1, 8/9)` -> `0x14` (`Attribute_Not_Supported`); `GAS(0x33, 1, 7)` -> PV (`INT`/`REAL`); `SAS(0x33, 1, 3)` (and `Attr 8` if ever enabled) in `Executing` -> `0x0C`; invalid `Attrs 11,12,17,3,4` (and `96` if `[esi+0x3f0]==1`) -> `0x09`.
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-38, §6-39.9.5 Table 6-39.14; `CIP_PCTS` §4.36 pp.289–298; RVA `0x3ba3d8`.
  - **Observation vs Inference:** Direct observation (caveat: `0x0d52ce..0x0d537f` probes `Attr 99` on insts `2..254` expecting `0x03`/`0x20` when `[esi+0x2f4]!=0`, conditional flag origin not traced beyond constructor).

### 3.16 `CSGCObjTest` (`0x34` S-Gas Calibration)

- **`SGC-01` — `0x4B` `Get_All_Instances` (6B Records) & Multi-Instance Cross-Check**
  - **VA / RVA:** `0x004d3970` / `0x0d3970` (`0x0e715d` `push 0x7ba490` `'Get_All_Instances'`; `0x0e7192` start of `0x34` STC attr-name assignments)
  - **Trigger & Prerequisites:** Sends Class-level service `0x4B` to `(0x34, 0)` with `0` bytes; parses `count: u16 LE` + `count * 6B` records (`[inst_id: u16, gas_std_num: u16, valid_sensor_inst: u16]`).
  - **CAN Frames & Timing:** Request `[src, 0x4B, 0x34, 0x00]` -> Response `[src, 0xCB, count_lo, count_hi, N x 6B]` (for `h06` 5 instances = `2 + 30 = 32` bytes, fragmented over Explicit!). For each record, reads `GAS(0x34, inst, 3)` (must match `gas_std_num`), `GAS(0x34, inst, 4)` (must match `valid_sensor_inst`), and `GAS(0x31, valid_sensor_inst, 6)`. Attrs `3..10` (`Gas Standard Number`, `Valid Sensor Instance`, `Gas Symbol SHORT_STRING`, `Full Scale`, `Additional Scaler`, `Calibration Date`, `Calibration Gas Number`, `Gas Correction Factor`) + Subclass `01` (`95`, `96`, `99=1`).
  - **Spec / Log:** Vol 1 Ed. 3.37 §5A-39; `CIP_PCTS` §4.37 pp.299–307.
  - **Observation vs Inference:** Direct observation.

### 3.17 `CStcData` & `3.18` `CRunTestsCfg` (STC, EDS & CLI Configuration Rules)

- **`STC-01` — `CStcData` Validation & Cross-Object STC Gates** (`VA 0x004e43e0` / `RVA 0x0e43e0`, range `0x0e43e0..0x0e44d7` (`ret` at `0x0e44d7`); `Protocol Test Proc §5 pp.8-11`, `User Manual pp.51-54`)
  - **Observation:** Enforces `StcRev Data |1.26|CT31.4-DN|...`, `dpo.dat` Profile `039`, rejects `Attr 27` & `Attr 30` set together (`0x0e444d` `cmp dword ptr [eax+4], 1` / `0x0e4453` `push 0x7bd1d8`), rejects `'|'` (`0x0e44e0..0x0e4517` via `0x0e450a`), forbids `0x33` Attr `8/9` (`0x3ba3d8`), requires `0x03` Attrs `6..9` when switches can differ (`0x0502dd..0x05035e`), gates `0x05` `Apply_Attributes` (`0x046576`), and checks Poll Input `0x05/2/14` (`0x01f065`, `2/6`) & Poll Output `0x05/2/16` (`0x01f13d`/`0x01f146`, `7` vs `8/19/20`) when `DevProfile=0x1A` (`0x01f033`).
- **`CFG-01` — `CRunTestsCfg` `MacID=63` Rule, CLI `.cfg` Parser & 68-Entry Table** (`VA 0x004b7c6a` / `RVA 0x0b7c6a`; CLI `0x03b0a0..0x03b55f` & `0x03b570..0x03be9c`)
  - **Observation:** Warns/fails Conformance Mode if `MacID == 63` (`0x0b7c77`); iterates 68-entry test table `0x86db20..0x86dd40`; parses all 16 CLI `.cfg` keys (`0x03b0c4..0x03b55f` & key loop `0x03b6a9..0x03bd77` inside `0x03b570..0x03be9c`).

---

## 4. `.stc`, `.eds`, CLI `.cfg` Rules & 5-Run Conformance Matrix

### 4.1 `.stc` Rules (`CStcData` & `dpo.dat` Profile `039`)

1. **Header & Identity (`GT-2000-D-0X27.stc` L1–4, L29):** `StcRev Data |1.26|CT31.4-DN|<name>|<serial>| DevData |<mac>|...|...|<baud>|<reset_ms>|...||DNet|`; `DevProfile |39|Enhanced Mass Flow Controller|,04,05,...,48,49,50,51,52,...|`; `[<01>]` `IAL` must match `VID`, `DeviceType=39`, `ProdCode`, `Maj.Min`, `ProdName`.
2. **`dpo.dat` Line 42 (EMFC):** `039|Enhanced Mass Flow Controller|001|002|-03|004|-05|-06|-15|-16|-43|048|049|050|051|052|-55|-241|-242|-243|-244|-245|-246|` — `001,002,004,048..052` mandatory; `003,005` DeviceNet-required; `006` (`Connection Manager`) forbidden in Group 2 Only (`0x0ae9b6`).
3. **Mandatory Cross-Section Rules Verified in Binary:**
   - `0x03` (`[<03>]`): `0x0502dd..0x05035e` requires `Attrs 6..9` (`IAG` indices `5..8`) if `MAC Set` / `CRate Set` hardware switches can differ from online address/baud.
   - `0x04` (`[<04a>]` / `[<04b>]`): List ONLY implemented EMFC assemblies (`{2,6,14,18,21,23}` Input, `{7,8,19,20}` Output for full EMFC); EMFC `case 18` (`0x01bdaf..0x01bee0`, `0x01be41` `[ebp+ebx-0x2c]==0`) explicitly allows Output `7, 8, 19, 20` and `case 14` (`0x01dfc2..0x01e02b`) requires `2, 14, 21, 23` always and `6, 7, 8, 18, 19, 20` in INT mode (`[esi+0x39c]==0`). Input `2/6` & Output `7` remain recommended CIP Poll defaults (`0x05/2/14` `0x01f065` & `0x05/2/16` `0x01f13d`/`0x01f146` execute in `DNetCT.exe` only when `0x01f033` matches `DevProfile=0x1A` `MFC`).
   - `0x05` (`[<05a>]` / `[<05b>]`): Leave `CSP`/`ISP` `Reset (0x05)` & `Apply (0x0D)` unchecked unless implemented (`0x046576`).
   - `0x31` (`[<49b>]` / `[<49a>]`): Flow Inst `1` sets `Attr 99 = 1`; Pressure/Temp Insts `2, 3` leave `Attr 99 = 0`.
   - `0x33` (`[<51a>]`): `IAG`/`IAS` indices `7` (`Attr 8`) and `8` (`Attr 9`) MUST be blank (`0x3ba3d8`).
   - `0x34` (`[<52b>]`): `CS` enables `0x4B`; `OPT` lists all gas instances (`1..5` for `h06`).
   - **Buffer Alignment:** `Frag Impl` Explicit buffer must match `DN_EXPLICIT_CAPACITY = 64` (not legacy `16` in `GT-2000-D-0X27.stc` L12!) and I/O `16`.
   - **Syntax Guard (`0x0e43e0`):** `Attr 27` and `Attr 30` cannot be set together (`0x0e444d`/`0x0e4453`); `'|'` forbidden in input strings (`0x0e450a`).

### 4.2 `.eds` Rules (Vol 3 Ch. 7 & GP200 Reference)

- **`[Device]`:** `VendCode = 1813` (`0x0715`), `ProdType = 39` (`0x27`), `ProdTypeStr = "Mass Flow Controller, Enhanced"`, `ProdCode`, `MajRev`, `MinRev`, `ProdName` MUST match `0x01` Identity & `.stc`.
- **`[IO_Info]`:** `Default = 0x0001` (Poll); `PollInfo = 0x0001, <default_in_idx>, <default_out_idx>` with default output pointing to Assembly `7` (`20 04 24 07 30 03`, 2B) and default input e.g. Assembly `2` (3B) or `21` (7B); declare every implemented Input/Output Assembly with exact byte sizes (`{2:3, 6:8, 7:2, 8:3, 14:5, 18:14, 19:4, 20:5, 21:7, 23:13}`) — avoid GP200 EDS line 680 comment typo (`"22"` on Assembly `23`).
- **`[DeviceNet Class]` / Switches (Vol 3 §7-3):** Declare `BaudRate125K/250K/500K` and `Switch` / `SoftwareSettable` consistent with `0x03` and `.stc`.

### 4.3 CLI `.cfg` Keys (`0x03b0a0..0x03b55f` & `0x03b570..0x03be9c`, loop `0x03b6a9..0x03bd77`)

Verified exact `.rdata` keys parsed by `DNetCT <Configure File>`:  
`STC FILE =`, `HOST IP =`, `POWER OFF COMMAND =`, `POWER ON COMMAND =`, `WAIT TIME SECONDS BETWEEN OFF AND ON =`, `RUN TYPE1/2 RESET = YES|NO`, `TEST OBJECT CODE = <decimal>`, `TEST PROFILE = YES|NO`, `TEST ENCAPSULATION = YES|NO`, `POWER CONTROL TEST = YES|NO`, `TEST STANDARD = YES|NO`, `TEST SAFETY = YES|NO`, `RUN AUDIT = YES|NO`, `SAFETY FORMAT = BASE|EXTENDED`, `SAFETY TEST = <num>`, `SAFETY CONFIG = <TSCP|...>`.

### 4.4 5-Run Conformance Matrix (`Protocol Test Procedure` Table 8.1 & `0x0b7c6a`)

| Run | Baud | DNetCT Mode | Scope | MAC / Switch Rule |
|---|---|---|---|---|
| `500K1` | 500 kbps | Developer Mode | Identity Object (`0x01`) + Type 1 Reset | Per Table 3.1 |
| `125K` | 125 kbps | Conformance Mode | Full Standard Tests (incl. DupMAC net power cycle) | `MacID != 63` (`0x0b7c6a`) |
| `250K` | 250 kbps | Conformance Mode | Full Standard Tests | `MacID != 63` |
| `500K2` | 500 kbps | Conformance Mode | Full Standard Tests + Profile Verification (`0x27`) | `MacID != 63` |
| `500K3` | 500 kbps | Developer Mode | DeviceNet Object (`0x03`) Switch Test (`0,21,42,63,>63`) + NS LED | PC MAC not in `{0,21,42,63}` (`0x052116`) |

---

## 5. Unified Gap Matrix (`e:\workspace\devicenet-rs` & `e:\workspace\bd_h06_firmware`)

| Gap ID | Area | CT31.4 / Spec Requirement | `devicenet-rs` Current State (`file:line`) | `bd_h06_firmware` Current State (`file:line`) | Severity | Target Milestone |
|---|---|---|---|---|---|---|
| `GAP-01` | `>0x7F` Explicit Service Drop | Drop `svc > 0x7F` with `0x7FF` (no reply) (`0x099e98`, `0x04d66e`, `0x0fe610`) | **PASS**: `crates/devicenet-device/src/explicit.rs:226-233, 307-317, 405-412, 441-459, 569-585` silently drop `service & 0x80 != 0` | **PASS**: legacy `ucp_devicenet.c` replaced by `APP/devicenet/adapter/devicenet_port.c:324-376` routing all CAN RX through `dn_device_on_frame` | **P0** | M3 (reg), M4 (port) |
| `GAP-02` | `0x03` Attrs `6..=9`, `MsgID 6` & Switch `>63` Fault | Attrs `6..=9` required if switches can differ (`0x0502dd..0x05035e`); switch `>63` faults (`0x051f35`); `MsgID 6` returns `94 02 03` (`0x04d590`) | **PASS**: `crates/devicenet-device/src/builtin_objects.rs:555-630` & `switches.rs:148-182` implement Attrs `1..=9`, live/latched switch tracking, and PGM mode; `MsgID 6` (`explicit.rs:128-157`) returns `94 02 03` | **PASS**: `BSP/drv_address.c:183-203` (`drv_address_get_dnet_mac_raw`) preserves raw `0..=99` incl. `>63` PGM; `APP/devicenet/adapter/devicenet_port.c:137-201, 378-456` wires boot & debounced live switches to `devicenet-ffi` | **P1** | M3, M4 |
| `GAP-03` | `0x04` Assembly & `0x05` Connection Edge Cases | WTA guarded in `Configuring`; EPR rounded **up**; `PIT<=EPR` across `Configuring` & `Established`/`SET(Attr 9)`; `Reset(0x05)`/`Apply(0x0D)` match STC (`0x046576`); EMFC `0x27` sizing/IO (`0x01bdaf..0x01bee0`, `0x01be41`, `0x01dfc2..0x01e02b`); recommended Poll defaults Input `2/6` & Output `7` (`0x01f05c..0x01f1c1` gated by `0x01f033` on `DevProfile=0x1A` `MFC` only) | **PASS**: `crates/cip-semiconductor-objects/src/profile.rs:259-329` enforces EMFC assembly sizing/exclusivity; `crates/devicenet-device/src/predefined/connection_obj.rs:86-125, 320-371` enforce `EPR`/`PIT`/`WTA` transitions and return `0x08` for `0x05/0x0D` | **PASS**: `APP/devicenet/adapter/devicenet_port.c:45-82, 203-234` & `dnet_port_process.c:59-232` delegate `0x04`/`0x05` to `devicenet-ffi`; Connection Reset/Apply disabled in `h06_emfc.stc` | **P1** | M3, M4, M5 |
| `GAP-04` | Group 2 Only Explicit+Poll Concurrency & `0x2B` | Concurrent Explicit+Poll (`0x061c70`); `0x2B` `16 ms` default `Ack_Timer` (`0x009e80`) | **PASS**: `crates/devicenet-device/src/device.rs:921-950`, `crates/devicenet-device/src/explicit.rs:216-254` independent endpoints + `ReceiveBusy` backpressure; `crates/devicenet-ffi/src/device.rs:69-72` (`DN_EXPLICIT_CAPACITY=64, DN_IO_CAPACITY=255`); `0x2B` implemented | **PASS**: `APP/devicenet/adapter/devicenet_port.c:324-376, 483-500, 640-701` preserve RX frames on `DN_BUSY` and use non-blocking tagged CAN TX | **P1** | M4 |
| `GAP-05` | Dup MAC Net Power Cycle, BOI/Bus-Off, Filters & Reset TX Confirm | Net power cycle DupMAC (`0x057de4`); `BOI` + Bus-Off counter; `<3.3s` EM stop after `0x85` TX confirm (`0x063370`); Group 1/2/3/4 RX | **PASS**: `crates/devicenet-core/src/network.rs:109-193` (`1000 ms` x2 + `bit7`); `crates/devicenet-device/src/builtin_objects.rs:632-657`, `lifecycle.rs:200-248, 334-388`, `device.rs:981-1062` (`BOI`, Bus-Off, TX-confirmed Reset & token completion) | **PASS**: `BSP/drv_can.c:332-399, 534-631`; `MainBoard_DNET/Core/Src/can.c:41-93`; `APP/devicenet/adapter/devicenet_port.c:236-322` & `dnet_port_process.c:604-634` wire `drv_can_config_devicenet_filters`, tagged TX completion, BOI bus-off recovery, and TX-confirmed Reset | **P0** | M4 |
| `GAP-06` | `0x30` Supervisor Opcodes, Attr `8` RO & Exception Detail | `0x05` Reset, `0x06` Start, `0x07` Stop, `0x4B` Abort, `0x4C` Recover, `0x4E` Diagnostics; Attr `8` RO; EMFC Detail 2B+2B+1B (`0x0c6fd0`) | **PASS**: `crates/cip-semiconductor-objects/src/standard/supervisor.rs:203-275, 277-340` implement `0x05/0x06/0x07/0x4B/0x4C/0x4E`, Attr `8` RO guard, and EMFC `2B+2B+1B` Exception Detail | **PASS**: `APP/devicenet/adapter/dnet_port_objects.c:249-261`, `dnet_port_process.c:281-403`, and `APP/application.c:857-880, 994-1097` wire all `0x30` FSM commands and typed EMFC Exception Detail | **P0** | M3, M4 |
| `GAP-07` | `0x31` Sensor `Zero_Adjust`/`Gain_Adjust`, Attr `35`, Units & Subclass `01` | `Attr 35` `UINT` (`0..N`) checking `0x34/<id>/4`; `0x4B/0x4C` + `0x15` on 5B (`0x0c29a0`); per-instance EMFC units (`0x0bfb50`); unsupported `Attr 99` -> `0x14` | **PASS**: `crates/cip-semiconductor-objects/src/standard/sensor.rs:86-125, 142-220` implement `UINT` Attr `35` cross-check, `0x4B`/`0x4C` calibration services, and `Attr 99` `0x14` for insts `2..3` | **PASS**: `APP/devicenet/adapter/dnet_port_objects.c:1253-1268, 1439-1482`, `dnet_port_process.c:236-279`, and `APP/sensor.c:416-482, 823-920` wire `Zero_Adjust`/`Gain_Adjust`, per-instance units, and `UINT` Attr `35` | **P0** | M3, M4 |
| `GAP-08` | `0x32` Actuator & `0x33` Controller Attr `7, 8, 9` & `0x0C` Conflict | `0x33` Attr `7` PV supported; Attr `8/9` forbidden (`0x14`, `0x3ba3d8`); `0x0C` `Object_State_Conflict` on `0x33` `Attr 3` (& `8` if enabled, `0x0d4ea0`) & `0x32` (`0x0b95c0`); unsupported `Attr 99` -> `0x14` | **PASS**: `crates/cip-semiconductor-objects/src/numeric.rs:501-585`, `standard/actuator.rs:28-55`, and `standard/controller.rs:12-82` implement `0x33` Attr `7` PV, `0x14` rejection on Attrs `8/9/99`, and Supervisor state conflict guards | **PASS**: `APP/devicenet/adapter/dnet_port_process.c:131-194`, `dnet_port_objects.c:1506-1650`, and `APP/control.c:570-632` enforce Supervisor `Idle`/`Executing` state guards before actuator/valve writes | **P1** | M3, M4 |
| `GAP-09` | `0x34` Gas Cal `0x4B` `Gas_List` (6B), Multi-Inst & Buffer Sizing | Multi-inst `1..N`; Attr `3` RO `UINT` GasStd, Attr `4` RO `UINT` Sensor, Attr `5` `SHORT_STRING`, Attrs `6..10,95,96,99=1` (`0x0e715d, 0x0e7192`); `0x4B` `[count:u16]+N*6B` (`0x0d3970`); `Bytes >= 64B` | **PASS**: `crates/cip-semiconductor-objects/src/standard/types.rs:338-371` (`64B` `StandardBytes`), `standard/gas_cal.rs:18-142`, `standard/mod.rs:140-205`, `crates/devicenet-emfc/src/lib.rs:102-131`, and `crates/devicenet-ffi/include/devicenet_profiles.h:380-443` implement multi-inst `0x34`, Subclass `01`, typed `GasFullScale`, and visitor-based `0x4B` `6B` records | **PASS**: `APP/devicenet/adapter/dnet_port_objects.c:940-1040, 1042-1183` wire all 5 h06 gas slots via `dnet_obj_visit_gas_calibrations` and typed `GasFullScale` | **P0** | M3, M4 |
| `GAP-10` | `h06` Device Type Identity (`0x001A` -> `0x0027` EMFC) | Identity `0x0027`, Supervisor `"EMFC"`, EMFC assemblies | **PASS**: `crates/devicenet-emfc/src/lib.rs:102-131, 288-344` implement `0x0027` & all 10 EMFC assemblies | **PASS**: `APP/parameter.c:88, 97` updated to `0x0027` and `"EMFC"`; `APP/devicenet/adapter/devicenet_port.c:102, 622-628` enforce `DN_DEV_TYPE_EMFC` and bind `dn_emfc_init` | **P0** | M4 |
| `GAP-11` | `scripts/test-ffi.ps1` Stale Filenames & Header Compat | Working C ABI & Cortex-M test runner; C99/C11/ArmClang compatibility | **PASS**: `scripts/test-ffi.ps1:49-68, 70-145` verify all C ABI & Cortex-M0/M4F tests; `crates/devicenet-ffi/include/devicenet.h:148-160` uses portable `uint64_t words[]` storage across C99/C11/C++17/AC6 | **PASS**: `MainBoard_DNET/MDK-ARM/BD_H06_MainBoard_DNET.uvprojx` builds cleanly on Keil MDK AC6 (`ARMCLANG V6.24`, 0 errors, 0 warnings) | **P1** | M2, M3 |
| `GAP-12` | `.stc`, `.eds` & CLI `.cfg` Synchronization | Clean `h06_emfc.stc` & `h06_emfc.eds` synchronized with M4 firmware & Table 8.1 5-run matrix | **N/A** (external testware) | **PARTIAL**: `APP/devicenet/DeviceNet/h06_emfc.eds` & `h06_emfc.stc` created & software-verified (`MainBoard_DNET/MDK-ARM/BD_H06_MainBoard_DNET.uvprojx`); live DNetCT.exe 5-run hardware logs pending bench execution | **P1** | M5 |

---

## 6. Reproducible Verification

Run the automated binary, schema, cross-file, and `file:line` verifier:

```powershell
python e:\workspace\devicenet-rs\scripts\verify_ct31_4_catalog.py
```

**Invalidation Conditions:** Any change to `DNetCT.exe` SHA-256 invalidates all RVA/VA landmarks; any edits to `devicenet-rs` or `bd_h06_firmware` after `2026-12-07` supersede the corresponding `file:line` citations in Section 5.
