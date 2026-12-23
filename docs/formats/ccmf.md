# CCmF: Axiom "Resource Composite File"

This is the container under every Bryce 3D document and library: `.br3`, `.mat`, `.obp`, `.bsk`, `.brt`, `.tme` and `prog/Data/*.dat`. The implementation is `Axiom.dll` (`CCmFile`, `CResourceEnv`, `CResTypeTable`, `CMasterTable`, `CSpoolMem`). The reader is `crates/vybe-ccmf`, and it parses all 169 CCmF files on the CD.

All container structures are **big-endian**. Resource *payloads* are not: they are written by each class's own serializer, and those seen so far are little-endian in-memory dumps.

## File header (0x000–0x247)
| Offset | Size | Field |
|---|---|---|
| 0x000 | 512 | NUL-padded identify string `CCmF - Universal - Axiom - AGP - Composite File Management System …` (checked against `kIdentify`) |
| 0x200 | 32 | Format string, e.g. `Resource Composite File` |
| 0x220 | 32 | Reserved. The last two u32s must be 0 (`ValidateHeader` returns 4 or 5 otherwise) |

## Directory info (0x248, 0x48 bytes)
| Offset | Type | Field |
|---|---|---|
| +0x00 | u8 | directory entry "used" flag (1) |
| +0x04 | u32 | directory size in bytes |
| +0x08 | u32 | file offset of the directory's first block |
| +0x0C | u8 + 2×u32 | free-space entry (same shape) |
| +0x18 | u32 | slot count (directory size / 12) |
| +0x1C | u32 | slots in use (≤ slot count) |
| +0x20 | u32 | grow-by when the directory is expanded |

## Blocks
Every entry, the directory included, is stored as a chain of blocks. Each block has this layout:
```
u32 capacity     // bytes reserved, including this 12-byte header
u32 length       // payload bytes in this block
u32 next_offset  // absolute file offset of the next block, 0 = last
u8  payload[length]
```
An entry's bytes are the concatenated payloads, and their total must equal the size in its slot (`CCmFile::ReadE`).

## Directory slots (12 bytes each)
`u8 used, u8 pad[3], u32 size, u32 first_block_offset`. Unused slots (`used == 0`) keep stale **little-endian** memory, so ignore their fields. An entry id is its slot index.

## Resource layer
Entries 0–15 are reserved and empty. Tables are serialized `CSpoolMem` arrays held in two entries: entry `N` holds the records, and entry `N+1` holds a 32-byte table header:
```
u32 record_len, u32 capacity, u32 grow_by, u32 count, u32 reserved[4]
```
The records entry is `capacity × record_len` bytes. Only the first `count` records are valid.

- **Master type table:** records at entry **16**, header at 17. It has 32-byte records:
  `char type_name[16]; u32 res_table_entry; u32 res_table_entry_plus_1; u32 reserved[2]`.
  The name bytes after the NUL are uninitialised memory.
- **Per-type resource table:** records at `res_table_entry`. It has 60-byte records (`CResEntry`):
  `u32 id; u32 data_entry; u32 aux_entry; char name[32]; u32 user[4]`.
  `data_entry` holds the payload. `aux_entry` is a table header when the payload is itself a table, and is usually an empty entry.

Resources that make up one logical item share an `id`. A sky preset, for example, is `C3dBaseSky` + `C3dSunLight` + `skyprevcimage` + `CPresetDescr`, all with the same id. Payload cross-references point at other resources' ids: the `xtrb` marker in `C3dBaseSky` is followed by `C3dTexture` ids.

## Types seen on the CD
- `.bsk`: C3dBaseSky, C3dSunLight, C3dTexture, CPresetDescr (preset name, NUL-terminated at offset 0), skyprevcimage.
- `.mat`: C3dBaseMaterial, C3dTexture, CPictTexture, C3dCImage, matprevcimage, CPresetDescr, `Mat_e*` animation channels, 3dTxt_TxtData.
- `.obp`: C3dRootObjList/C3dObjList/C3dGroupType, primitives (C3dCube/Sphere/Cone/Cylinder/TorusType/Pyramid/Square/Circle), C3dHeightField, C3dTriMeshType2, C3dPath, `Obj_e*` transform channels, objprevcimage, objpresetdesc.
- `.br3`: everything above, plus C3dBaseCamera, lights (C3dSphereLight, C3dConeLight, C3dCubeLight), brycedocset, and the `Sky_e*`/`Cam_e*`/`SunL_e*` animation channels.
- `.brt`: C3dTexture, txtprevcimage, txtpresetdesc.
- `.dat` (UI): elem, ImageIV32ARGB, imel, ixtx, menu, canv, fonts, and similar.
