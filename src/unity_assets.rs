use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const CLASS_TEXTURE2D: i32 = 28;
pub const CLASS_TEXT_ASSET: i32 = 49;
pub const TYPE_MONOBEHAVIOUR_FONT: i32 = -2;

const HEADER_SIZE: u64 = 20;
const OBJECT_ENTRY_SIZE: usize = 20;
const OBJECT_ALIGN: u64 = 8;
const MAX_METADATA_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB safety cap

#[derive(Debug, Clone)]
pub struct ObjectInfo {
    pub path_id: u32,
    pub byte_start: u32,
    pub byte_size: u32,
    pub type_id: i32,
    pub class_id: i32,
}

#[derive(Debug)]
pub struct SerializedFileV9 {
    pub metadata_size: u32,
    pub file_size: u32,
    pub version: u32,
    pub data_offset: u32,
    pub endian_pad: [u8; 4],
    #[allow(dead_code)]
    pub unity_version: String,
    pub meta_prefix: Vec<u8>,
    pub objects: Vec<ObjectInfo>,
    pub meta_suffix: Vec<u8>,
    pub pre_data_padding: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct RepackStats {
    pub textures_replaced: usize,
    pub monobehaviours_replaced: usize,
    pub text_assets_replaced: usize,
    pub original_size: u64,
    pub new_size: u64,
}

#[derive(Debug, Default)]
pub struct AssetReplacements {
    /// Map of UnityEX texture filename (e.g. "LargeNormalCN1x_0.tex", "helpSlide03-CN_00001.tex") -> raw .tex bytes
    pub textures: HashMap<String, Vec<u8>>,
    /// Map of 1-based index (e.g. 3 for "resources_00003.-2") -> complete MonoBehaviour raw bytes
    pub monobehaviours_m2: HashMap<usize, Vec<u8>>,
    /// Replacement raw .mo script bytes for the Chinese TextAsset (`code_00002`)
    pub code_cn_script: Option<Vec<u8>>,
}

fn align4(n: usize) -> Option<usize> {
    n.checked_add(3).map(|v| v & !3)
}

fn align8_u64(n: u64) -> Option<u64> {
    n.checked_add(OBJECT_ALIGN - 1).map(|v| v & !(OBJECT_ALIGN - 1))
}

fn checked_u32_be(buf: &[u8], off: usize) -> Result<u32, String> {
    let end = off
        .checked_add(4)
        .ok_or_else(|| "バイナリ読み取りオフセットがオーバーフローしました".to_string())?;
    let slice = buf
        .get(off..end)
        .ok_or_else(|| format!("バイナリデータが途中で切れています (off={off}, len={})", buf.len()))?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn checked_u32_le(buf: &[u8], off: usize) -> Result<u32, String> {
    let end = off
        .checked_add(4)
        .ok_or_else(|| "バイナリ読み取りオフセットがオーバーフローしました".to_string())?;
    let slice = buf
        .get(off..end)
        .ok_or_else(|| format!("バイナリデータが途中で切れています (off={off}, len={})", buf.len()))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn checked_i32_le(buf: &[u8], off: usize) -> Result<i32, String> {
    let end = off
        .checked_add(4)
        .ok_or_else(|| "バイナリ読み取りオフセットがオーバーフローしました".to_string())?;
    let slice = buf
        .get(off..end)
        .ok_or_else(|| format!("バイナリデータが途中で切れています (off={off}, len={})", buf.len()))?;
    Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Reads a Unity length-prefixed 4-byte-aligned string from `buf` at offset 0.
/// Returns (decoded_name, padded_byte_length).
fn read_aligned_string(buf: &[u8]) -> Result<(String, usize), String> {
    let slen = checked_u32_le(buf, 0)? as usize;
    let aligned = align4(slen).ok_or_else(|| "アセット名長がオーバーフローしました".to_string())?;
    let padded = 4usize
        .checked_add(aligned)
        .ok_or_else(|| "アセット名ヘッダー長がオーバーフローしました".to_string())?;
    let str_end = 4usize
        .checked_add(slen)
        .ok_or_else(|| "アセット名終端がオーバーフローしました".to_string())?;
    if buf.len() < padded || str_end > buf.len() {
        return Err(format!(
            "アセット名サイズ不整合: len={slen}, padded={padded}, buf={}",
            buf.len()
        ));
    }
    let name = String::from_utf8_lossy(&buf[4..str_end]).into_owned();
    Ok((name, padded))
}

/// Validates a UnityEX `.tex` payload (Texture2D without `m_Name`).
pub fn validate_tex_payload(filename: &str, data: &[u8]) -> Result<(), String> {
    if data.len() < 56 {
        return Err(format!("{filename}: .tex データが短すぎます ({} bytes)", data.len()));
    }
    let img_sz_hdr = checked_u32_le(data, 8)? as usize;
    let img_sz_data = checked_u32_le(data, 52)? as usize;
    if img_sz_hdr != img_sz_data {
        return Err(format!(
            "{filename}: Texture2D ヘッダーの画像サイズが一致しません ({img_sz_hdr} != {img_sz_data})"
        ));
    }
    let expected = 56usize
        .checked_add(img_sz_data)
        .ok_or_else(|| format!("{filename}: Texture2D サイズ計算がオーバーフローしました"))?;
    if expected != data.len() {
        return Err(format!(
            "{filename}: Texture2D 全体サイズが一致しません (expected {expected}, got {})",
            data.len()
        ));
    }
    Ok(())
}

/// Validates GNU gettext `.mo` magic bytes.
pub fn is_valid_mo_magic(data: &[u8]) -> bool {
    if data.len() < 28 {
        return false;
    }
    let magic = &data[0..4];
    magic == [0xde, 0x12, 0x04, 0x95] || magic == [0x95, 0x04, 0x12, 0xde]
}

impl SerializedFileV9 {
    pub fn parse(path: &Path) -> Result<Self, String> {
        let mut f = File::open(path).map_err(|e| format!("ファイルを開けません ({}): {e}", path.display()))?;
        let actual_len = f
            .metadata()
            .map_err(|e| format!("ファイル情報を取得できません: {e}"))?
            .len();

        if actual_len < HEADER_SIZE {
            return Err("resources.assets が破損しています（ヘッダー不足）".to_string());
        }

        let mut hdr = [0u8; 20];
        f.read_exact(&mut hdr)
            .map_err(|e| format!("ヘッダー読み込み失敗: {e}"))?;

        let metadata_size = checked_u32_be(&hdr, 0)?;
        let file_size = checked_u32_be(&hdr, 4)?;
        let version = checked_u32_be(&hdr, 8)?;
        let data_offset = checked_u32_be(&hdr, 12)?;
        let endian_pad = [hdr[16], hdr[17], hdr[18], hdr[19]];

        if version != 9 {
            return Err(format!(
                "非対応の Unity アセット形式です (version={version}, 期待値=9 / Unity 4.x)"
            ));
        }
        if endian_pad[0] != 0 {
            return Err("ビッグエンディアン形式のアセットには未対応です".to_string());
        }
        if file_size as u64 != actual_len {
            return Err(format!(
                "ファイルサイズがヘッダー記載値と一致しません (header={file_size}, actual={actual_len})"
            ));
        }
        if (metadata_size as u64) > MAX_METADATA_BYTES {
            return Err(format!(
                "メタデータサイズが上限を超えています (metadata_size={metadata_size})"
            ));
        }
        let meta_end = HEADER_SIZE
            .checked_add(metadata_size as u64)
            .ok_or_else(|| "メタデータ終端計算がオーバーフローしました".to_string())?;
        if meta_end > actual_len {
            return Err(format!(
                "メタデータサイズがファイルサイズを超えています (meta_end={meta_end}, actual={actual_len})"
            ));
        }
        if (data_offset as u64) < meta_end || (data_offset as u64) > actual_len {
            return Err(format!(
                "data_offset が不正です (data_offset={data_offset}, meta_end={meta_end}, actual={actual_len})"
            ));
        }

        let mut meta = vec![0u8; metadata_size as usize];
        f.read_exact(&mut meta)
            .map_err(|e| format!("メタデータ読み込み失敗: {e}"))?;

        let pad_len = (data_offset as u64) - meta_end;
        let mut pre_data_padding = vec![0u8; pad_len as usize];
        f.read_exact(&mut pre_data_padding)
            .map_err(|e| format!("ヘッダーパディング読み込み失敗: {e}"))?;

        let nul_pos = meta
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| "Unity バージョン文字列の終端が見つかりません".to_string())?;
        let unity_version = String::from_utf8_lossy(&meta[..nul_pos]).into_owned();
        let mut pos = nul_pos + 1;

        if pos.checked_add(16).map(|end| end > meta.len()).unwrap_or(true) {
            return Err("メタデータ先頭テーブルが途中で途切れています".to_string());
        }
        let _target_platform = checked_u32_le(&meta, pos)?;
        pos += 4;
        let num_types = checked_i32_le(&meta, pos)?;
        pos += 4;
        if num_types != 0 {
            return Err(format!(
                "TypeTree 付きアセット (num_types={num_types}) には未対応です"
            ));
        }
        let big_id_enabled = checked_i32_le(&meta, pos)?;
        pos += 4;
        if big_id_enabled != 0 {
            return Err("64bit PathID 形式には未対応です".to_string());
        }
        let num_objs = checked_i32_le(&meta, pos)?;
        pos += 4;
        if num_objs <= 0 {
            return Err("オブジェクト数が不正です".to_string());
        }
        let num_objs = num_objs as usize;
        let table_bytes = num_objs
            .checked_mul(OBJECT_ENTRY_SIZE)
            .ok_or_else(|| "オブジェクトテーブルサイズがオーバーフローしました".to_string())?;
        let table_end = pos
            .checked_add(table_bytes)
            .ok_or_else(|| "オブジェクトテーブル終端がオーバーフローしました".to_string())?;
        if table_end > meta.len() {
            return Err("ObjectInfo テーブルがメタデータ範囲を超えています".to_string());
        }

        let meta_prefix = meta[..pos].to_vec();
        let mut objects = Vec::with_capacity(num_objs);
        let data_section_len = actual_len - data_offset as u64;

        for i in 0..num_objs {
            let off = pos + i * OBJECT_ENTRY_SIZE;
            let obj = ObjectInfo {
                path_id: checked_u32_le(&meta, off)?,
                byte_start: checked_u32_le(&meta, off + 4)?,
                byte_size: checked_u32_le(&meta, off + 8)?,
                type_id: checked_i32_le(&meta, off + 12)?,
                class_id: checked_i32_le(&meta, off + 16)?,
            };
            let obj_end = (obj.byte_start as u64)
                .checked_add(obj.byte_size as u64)
                .ok_or_else(|| format!("オブジェクト path_id={} の範囲計算がオーバーフローしました", obj.path_id))?;
            if obj_end > data_section_len {
                return Err(format!(
                    "オブジェクト path_id={} の範囲がファイルサイズを超えています",
                    obj.path_id
                ));
            }
            objects.push(obj);
        }

        let meta_suffix = meta[table_end..].to_vec();

        Ok(Self {
            metadata_size,
            file_size,
            version,
            data_offset,
            endian_pad,
            unity_version,
            meta_prefix,
            objects,
            meta_suffix,
            pre_data_padding,
        })
    }

    /// Streams `src_path` to `dst_path`, applying all matching `AssetReplacements`.
    pub fn repack_streaming<F>(
        &self,
        src_path: &Path,
        dst_path: &Path,
        replacements: &AssetReplacements,
        mut on_progress: F,
    ) -> Result<RepackStats, String>
    where
        F: FnMut(f32, &str),
    {
        let mut reader = BufReader::with_capacity(
            1024 * 1024,
            File::open(src_path).map_err(|e| format!("元アセットを開けません: {e}"))?,
        );

        let mut tex_name_counts: HashMap<String, usize> = HashMap::new();
        let mut code_occurrence: usize = 0;
        let mut m2_counter: usize = 0;

        let mut resolved: HashMap<usize, Vec<u8>> = HashMap::new();
        let mut tex_count = 0usize;
        let mut mb_count = 0usize;
        let mut txt_count = 0usize;

        on_progress(0.05, "対象アセットのインデックスを照合中...");

        for (idx, obj) in self.objects.iter().enumerate() {
            if obj.class_id == CLASS_TEXTURE2D {
                let peek_len = (obj.byte_size as usize).min(512);
                let mut peek = vec![0u8; peek_len];
                reader
                    .seek(SeekFrom::Start(self.data_offset as u64 + obj.byte_start as u64))
                    .map_err(|e| format!("シーク失敗: {e}"))?;
                reader
                    .read_exact(&mut peek)
                    .map_err(|e| format!("テクスチャ名読み込み失敗: {e}"))?;
                let (name, name_padded_len) = read_aligned_string(&peek)?;
                let occ = *tex_name_counts.get(&name).unwrap_or(&0);
                tex_name_counts.insert(name.clone(), occ + 1);

                let unityex_name = if occ == 0 {
                    format!("{name}.tex")
                } else {
                    format!("{name}_{occ:05}.tex")
                };

                if let Some(tex_body) = replacements.textures.get(&unityex_name) {
                    validate_tex_payload(&unityex_name, tex_body)?;
                    let mut full = Vec::with_capacity(name_padded_len + tex_body.len());
                    full.extend_from_slice(&peek[..name_padded_len]);
                    full.extend_from_slice(tex_body);
                    resolved.insert(idx, full);
                    tex_count += 1;
                }
            } else if obj.type_id == TYPE_MONOBEHAVIOUR_FONT {
                m2_counter += 1;
                if let Some(mb_bytes) = replacements.monobehaviours_m2.get(&m2_counter) {
                    if mb_bytes.len() < 16 || (obj.byte_size as usize) < 16 {
                        return Err(format!("resources_{m2_counter:05}.-2 のサイズが不正です"));
                    }
                    let mut orig_hdr = [0u8; 16];
                    reader
                        .seek(SeekFrom::Start(self.data_offset as u64 + obj.byte_start as u64))
                        .map_err(|e| format!("シーク失敗: {e}"))?;
                    reader
                        .read_exact(&mut orig_hdr)
                        .map_err(|e| format!("MonoBehaviourヘッダー読み込み失敗: {e}"))?;
                    if orig_hdr != mb_bytes[..16] {
                        return Err(format!(
                            "resources_{m2_counter:05}.-2 (path_id={}) の先頭ヘッダーが一致しません。ゲームバージョン違いの可能性があります。",
                            obj.path_id
                        ));
                    }
                    resolved.insert(idx, mb_bytes.clone());
                    mb_count += 1;
                }
            } else if obj.class_id == CLASS_TEXT_ASSET {
                if let Some(ref new_script) = replacements.code_cn_script {
                    let peek_len = (obj.byte_size as usize).min(128);
                    let mut peek = vec![0u8; peek_len];
                    reader
                        .seek(SeekFrom::Start(self.data_offset as u64 + obj.byte_start as u64))
                        .map_err(|e| format!("シーク失敗: {e}"))?;
                    reader
                        .read_exact(&mut peek)
                        .map_err(|e| format!("TextAsset名読み込み失敗: {e}"))?;
                    let (name, name_padded_len) = read_aligned_string(&peek)?;
                    if name == "code" {
                        let occ = code_occurrence;
                        code_occurrence += 1;
                        if occ == 2 {
                            let mut orig_full = vec![0u8; obj.byte_size as usize];
                            reader
                                .seek(SeekFrom::Start(self.data_offset as u64 + obj.byte_start as u64))
                                .map_err(|e| format!("シーク失敗: {e}"))?;
                            reader
                                .read_exact(&mut orig_full)
                                .map_err(|e| format!("TextAsset読み込み失敗: {e}"))?;

                            // Strict bounds check before reading m_Script length (prevents panic on corrupted assets)
                            let orig_script_len = checked_u32_le(&orig_full, name_padded_len)
                                .map_err(|_| {
                                    format!(
                                        "TextAsset (code_00002 / path_id={}) が破損しています（スクリプト長フィールド不足）",
                                        obj.path_id
                                    )
                                })? as usize;
                            let orig_script_padded = align4(orig_script_len).ok_or_else(|| {
                                format!(
                                    "TextAsset (code_00002 / path_id={}) のスクリプト長が不正です",
                                    obj.path_id
                                )
                            })?;
                            let orig_script_end = name_padded_len
                                .checked_add(4)
                                .and_then(|v| v.checked_add(orig_script_padded))
                                .ok_or_else(|| {
                                    format!(
                                        "TextAsset (code_00002 / path_id={}) のオフセットがオーバーフローしました",
                                        obj.path_id
                                    )
                                })?;
                            if orig_script_end > orig_full.len() {
                                return Err(format!(
                                    "TextAsset (code_00002 / path_id={}) が破損しています（本体長不足: expected>={}, actual={}）",
                                    obj.path_id,
                                    orig_script_end,
                                    orig_full.len()
                                ));
                            }
                            let orig_tail = &orig_full[orig_script_end..];

                            if !is_valid_mo_magic(new_script) {
                                return Err("翻訳用 code ファイルが有効な .mo バイナリではありません".to_string());
                            }

                            let new_script_padded = align4(new_script.len())
                                .ok_or_else(|| "翻訳テキスト長がオーバーフローしました".to_string())?;
                            let total_len = name_padded_len
                                .checked_add(4)
                                .and_then(|v| v.checked_add(new_script_padded))
                                .and_then(|v| v.checked_add(orig_tail.len()))
                                .ok_or_else(|| "TextAsset 出力長がオーバーフローしました".to_string())?;
                            let mut full = Vec::with_capacity(total_len);
                            full.extend_from_slice(&orig_full[..name_padded_len]);
                            full.extend_from_slice(&(new_script.len() as u32).to_le_bytes());
                            full.extend_from_slice(new_script);
                            full.resize(name_padded_len + 4 + new_script_padded, 0u8);
                            full.extend_from_slice(orig_tail);

                            resolved.insert(idx, full);
                            txt_count += 1;
                        }
                    }
                }
            }
        }

        if tex_count != replacements.textures.len() {
            return Err(format!(
                "テクスチャの一致件数が不足しています ({tex_count} / {})",
                replacements.textures.len()
            ));
        }
        if mb_count != replacements.monobehaviours_m2.len() {
            return Err(format!(
                "フォント定義 (.-2) の一致件数が不足しています ({mb_count} / {})",
                replacements.monobehaviours_m2.len()
            ));
        }
        if replacements.code_cn_script.is_some() && txt_count != 1 {
            return Err("置換対象の中国語 TextAsset (code_00002) が見つかりませんでした".to_string());
        }

        on_progress(0.15, "新しい resources.assets を構築中...");

        let mut new_objects = self.objects.clone();
        let mut cur_rel_off: u64 = 0;
        for (idx, obj) in new_objects.iter_mut().enumerate() {
            if idx > 0 {
                cur_rel_off = align8_u64(cur_rel_off)
                    .ok_or_else(|| "出力オフセット計算がオーバーフローしました".to_string())?;
            }
            let new_size = resolved
                .get(&idx)
                .map(|v| u32::try_from(v.len()))
                .transpose()
                .map_err(|_| "置換オブジェクトサイズが 4GB を超えました".to_string())?
                .unwrap_or(obj.byte_size);
            obj.byte_start = u32::try_from(cur_rel_off)
                .map_err(|_| "出力ファイルサイズが 4GB 上限を超えました".to_string())?;
            obj.byte_size = new_size;
            cur_rel_off = cur_rel_off
                .checked_add(new_size as u64)
                .ok_or_else(|| "出力ファイルサイズ計算がオーバーフローしました".to_string())?;
        }

        let new_file_size_u64 = (self.data_offset as u64)
            .checked_add(cur_rel_off)
            .ok_or_else(|| "出力ファイルサイズがオーバーフローしました".to_string())?;
        let new_file_size = u32::try_from(new_file_size_u64)
            .map_err(|_| "出力ファイルサイズが 4GB 上限を超えました".to_string())?;

        let out_file = File::create(dst_path)
            .map_err(|e| format!("出力ファイルを作成できません ({}): {e}", dst_path.display()))?;
        let mut writer = BufWriter::with_capacity(1024 * 1024, out_file);

        writer
            .write_all(&self.metadata_size.to_be_bytes())
            .and_then(|_| writer.write_all(&new_file_size.to_be_bytes()))
            .and_then(|_| writer.write_all(&self.version.to_be_bytes()))
            .and_then(|_| writer.write_all(&self.data_offset.to_be_bytes()))
            .and_then(|_| writer.write_all(&self.endian_pad))
            .map_err(|e| format!("ヘッダー書き込み失敗: {e}"))?;

        writer
            .write_all(&self.meta_prefix)
            .map_err(|e| format!("メタデータ先頭書き込み失敗: {e}"))?;
        for obj in &new_objects {
            writer
                .write_all(&obj.path_id.to_le_bytes())
                .and_then(|_| writer.write_all(&obj.byte_start.to_le_bytes()))
                .and_then(|_| writer.write_all(&obj.byte_size.to_le_bytes()))
                .and_then(|_| writer.write_all(&obj.type_id.to_le_bytes()))
                .and_then(|_| writer.write_all(&obj.class_id.to_le_bytes()))
                .map_err(|e| format!("オブジェクトテーブル書き込み失敗: {e}"))?;
        }
        writer
            .write_all(&self.meta_suffix)
            .and_then(|_| writer.write_all(&self.pre_data_padding))
            .map_err(|e| format!("メタデータ末尾書き込み失敗: {e}"))?;

        let total = self.objects.len();
        let zeros = [0u8; 8];
        let mut written_rel: u64 = 0;

        for (idx, (orig_obj, new_obj)) in self.objects.iter().zip(new_objects.iter()).enumerate() {
            let target_rel = new_obj.byte_start as u64;
            if target_rel > written_rel {
                let pad = (target_rel - written_rel) as usize;
                writer
                    .write_all(&zeros[..pad])
                    .map_err(|e| format!("アラインメント書き込み失敗: {e}"))?;
                written_rel = target_rel;
            }

            if let Some(bytes) = resolved.get(&idx) {
                writer
                    .write_all(bytes)
                    .map_err(|e| format!("置換アセット書き込み失敗: {e}"))?;
                written_rel += bytes.len() as u64;
            } else {
                reader
                    .seek(SeekFrom::Start(
                        self.data_offset as u64 + orig_obj.byte_start as u64,
                    ))
                    .map_err(|e| format!("元データシーク失敗: {e}"))?;
                let mut limited = reader.by_ref().take(orig_obj.byte_size as u64);
                let copied = io::copy(&mut limited, &mut writer)
                    .map_err(|e| format!("元データコピー失敗: {e}"))?;
                if copied != orig_obj.byte_size as u64 {
                    return Err(format!(
                        "コピーサイズ不整合 (path_id={}, expected={}, copied={copied})",
                        orig_obj.path_id, orig_obj.byte_size
                    ));
                }
                written_rel += copied;
            }

            if idx % 200 == 0 || idx + 1 == total {
                let pct = 0.15 + 0.75 * ((idx + 1) as f32 / total as f32);
                on_progress(
                    pct,
                    &format!("resources.assets 書き出し中 ({}/{total})...", idx + 1),
                );
            }
        }

        writer
            .flush()
            .map_err(|e| format!("出力ファイルのフラッシュ失敗: {e}"))?;
        let out_file = writer
            .into_inner()
            .map_err(|e| format!("バッファ完了失敗: {e}"))?;
        out_file
            .sync_all()
            .map_err(|e| format!("ディスク同期失敗: {e}"))?;

        let actual_out = out_file
            .metadata()
            .map_err(|e| format!("出力ファイル検証失敗: {e}"))?
            .len();
        if actual_out != new_file_size_u64 {
            return Err(format!(
                "出力サイズ検証失敗 (expected={new_file_size_u64}, actual={actual_out})"
            ));
        }

        Ok(RepackStats {
            textures_replaced: tex_count,
            monobehaviours_replaced: mb_count,
            text_assets_replaced: txt_count,
            original_size: self.file_size as u64,
            new_size: actual_out,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_align_helpers() {
        assert_eq!(align4(0), Some(0));
        assert_eq!(align4(1), Some(4));
        assert_eq!(align4(4), Some(4));
        assert_eq!(align4(5), Some(8));
        assert_eq!(align8_u64(0), Some(0));
        assert_eq!(align8_u64(1), Some(8));
        assert_eq!(align8_u64(8), Some(8));
        assert_eq!(align8_u64(9), Some(16));
    }

    #[test]
    fn test_mo_magic() {
        let mut good = vec![0u8; 32];
        good[..4].copy_from_slice(&[0xde, 0x12, 0x04, 0x95]);
        assert!(is_valid_mo_magic(&good));
        assert!(!is_valid_mo_magic(b"not a mo file at all, too short"));
    }

    #[test]
    fn test_validate_tex_payload() {
        let mut buf = vec![0u8; 56 + 16];
        buf[8..12].copy_from_slice(&16u32.to_le_bytes());
        buf[52..56].copy_from_slice(&16u32.to_le_bytes());
        assert!(validate_tex_payload("ok.tex", &buf).is_ok());
        buf[52..56].copy_from_slice(&32u32.to_le_bytes());
        assert!(validate_tex_payload("bad.tex", &buf).is_err());
    }

    /// Regression test for Review #5: truncated TextAsset (`code_00002` has only 8 bytes, no script_len)
    /// must return Err cleanly instead of panicking with index out of bounds.
    #[test]
    fn test_corrupted_code_text_asset_returns_err_without_panic() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("resources.assets");
        let dst = tmp.path().join("out.assets");

        // Build a minimal valid v9 header with 3 TextAsset objects named "code":
        // 0 and 1 have normal payload, 2 (code_00002) is truncated to 8 bytes (only m_Name "code").
        let mut normal_code = Vec::new();
        normal_code.extend_from_slice(&4u32.to_le_bytes());
        normal_code.extend_from_slice(b"code");
        normal_code.extend_from_slice(&4u32.to_le_bytes());
        normal_code.extend_from_slice(b"abcd");
        normal_code.extend_from_slice(&0u32.to_le_bytes());

        let mut truncated_code = Vec::new();
        truncated_code.extend_from_slice(&4u32.to_le_bytes());
        truncated_code.extend_from_slice(b"code"); // len == 8, missing m_Script length!

        let payloads = [normal_code.clone(), normal_code, truncated_code];

        let mut meta = Vec::new();
        meta.extend_from_slice(b"4.2.0f4\0");
        meta.extend_from_slice(&5u32.to_le_bytes()); // platform
        meta.extend_from_slice(&0i32.to_le_bytes()); // num_types
        meta.extend_from_slice(&0i32.to_le_bytes()); // big_id
        meta.extend_from_slice(&3i32.to_le_bytes()); // num_objs

        let mut data = Vec::new();
        for (i, p) in payloads.iter().enumerate() {
            while data.len() % 8 != 0 {
                data.push(0);
            }
            let start = data.len() as u32;
            let size = p.len() as u32;
            data.extend_from_slice(p);

            meta.extend_from_slice(&((i + 1) as u32).to_le_bytes()); // path_id
            meta.extend_from_slice(&start.to_le_bytes());
            meta.extend_from_slice(&size.to_le_bytes());
            meta.extend_from_slice(&CLASS_TEXT_ASSET.to_le_bytes());
            meta.extend_from_slice(&CLASS_TEXT_ASSET.to_le_bytes());
        }
        // Minimal externals count = 0
        meta.extend_from_slice(&0u32.to_le_bytes());

        let meta_size = meta.len() as u32;
        let data_offset = ((20 + meta_size + 15) & !15) as u32;
        let pad_len = (data_offset - 20 - meta_size) as usize;
        let file_size = data_offset + data.len() as u32;

        let mut full = Vec::new();
        full.extend_from_slice(&meta_size.to_be_bytes());
        full.extend_from_slice(&file_size.to_be_bytes());
        full.extend_from_slice(&9u32.to_be_bytes());
        full.extend_from_slice(&data_offset.to_be_bytes());
        full.extend_from_slice(&[0u8; 4]);
        full.extend_from_slice(&meta);
        full.resize(20 + meta.len() + pad_len, 0);
        full.extend_from_slice(&data);
        std::fs::write(&src, &full).unwrap();

        let parsed = SerializedFileV9::parse(&src).unwrap();
        let mut fake_mo = vec![0u8; 32];
        fake_mo[..4].copy_from_slice(&[0xde, 0x12, 0x04, 0x95]);
        let reps = AssetReplacements {
            code_cn_script: Some(fake_mo),
            ..Default::default()
        };

        let res = parsed.repack_streaming(&src, &dst, &reps, |_, _| {});
        assert!(res.is_err(), "Truncated code_00002 must return Err, not panic");
    }

    /// Regression test for Review #5b: absurd metadata_size in header must fail before allocation.
    #[test]
    fn test_absurd_metadata_size_rejected_before_alloc() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("bad.assets");
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&0x7fff_ffffu32.to_be_bytes()); // huge metadata_size
        hdr.extend_from_slice(&20u32.to_be_bytes()); // file_size == 20
        hdr.extend_from_slice(&9u32.to_be_bytes());
        hdr.extend_from_slice(&20u32.to_be_bytes());
        hdr.extend_from_slice(&[0u8; 4]);
        std::fs::write(&src, &hdr).unwrap();

        let res = SerializedFileV9::parse(&src);
        assert!(res.is_err());
    }
}
