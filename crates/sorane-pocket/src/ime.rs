// SPDX-License-Identifier: AGPL-3.0-only
//! Built-in lightweight Japanese Romaji-to-Kana/Kanji Micro-IME for Cardputer Zero.
//! Supports an embedded core dictionary plus optional external SKK dictionaries.

use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImeAction {
    /// Key was not consumed by the IME; pass to the underlying editor/input.
    PassThrough,
    /// Key was consumed; UI should refresh the IME preedit/candidate bar.
    Consumed,
    /// IME committed text (and optionally requests passing the triggering key if needed).
    Commit(String),
}

pub struct MicroIme {
    pub enabled: bool,
    pub romaji: String,
    pub kana: String,
    pub converting: bool,
    pub candidates: Vec<String>,
    pub cand_idx: usize,
    dict: HashMap<String, Vec<String>>,
}

impl MicroIme {
    pub fn new() -> Self {
        let mut dict = build_builtin_dict();
        load_external_skk_dicts(&mut dict);
        Self {
            enabled: false,
            romaji: String::new(),
            kana: String::new(),
            converting: false,
            candidates: Vec::new(),
            cand_idx: 0,
            dict,
        }
    }

    pub fn toggle(&mut self) -> bool {
        if self.enabled {
            self.clear();
            self.enabled = false;
        } else {
            self.enabled = true;
        }
        self.enabled
    }

    pub fn clear(&mut self) {
        self.romaji.clear();
        self.kana.clear();
        self.converting = false;
        self.candidates.clear();
        self.cand_idx = 0;
    }

    pub fn has_preedit(&self) -> bool {
        !self.kana.is_empty() || !self.romaji.is_empty()
    }

    /// Returns a compact status line suitable for the 320px footer bar when preedit is active.
    pub fn footer_bar(&self) -> Option<String> {
        if !self.enabled || !self.has_preedit() {
            return None;
        }
        if self.converting && !self.candidates.is_empty() {
            let page_start = (self.cand_idx / 4) * 4;
            let mut bar = format!("[あ]{}▶", self.kana);
            for (i, cand) in self.candidates.iter().skip(page_start).take(4).enumerate() {
                let global_i = page_start + i;
                let marker = if global_i == self.cand_idx { "*" } else { "" };
                bar.push_str(&format!(" {}{}:{}", marker, i + 1, cand));
            }
            Some(bar)
        } else if self.romaji.is_empty() {
            Some(format!("[あ] {}  [Spc]変換 [Ent]確定", self.kana))
        } else {
            Some(format!("[あ] {}({})", self.kana, self.romaji))
        }
    }

    /// Process a key press while IME is enabled.
    /// `key_text` is the character or Slint key name, `is_enter` / `is_backspace` / `is_escape` / `is_tab`
    /// indicate special keys.
    pub fn handle_key(
        &mut self,
        key_text: &str,
        is_enter: bool,
        is_backspace: bool,
        is_escape: bool,
        is_tab: bool,
    ) -> ImeAction {
        if !self.enabled {
            return ImeAction::PassThrough;
        }

        if is_escape {
            if self.converting {
                self.converting = false;
                self.candidates.clear();
                self.cand_idx = 0;
                return ImeAction::Consumed;
            }
            if self.has_preedit() {
                self.clear();
                return ImeAction::Consumed;
            }
            return ImeAction::PassThrough;
        }

        if is_backspace {
            if self.converting {
                self.converting = false;
                self.candidates.clear();
                self.cand_idx = 0;
                return ImeAction::Consumed;
            }
            if !self.romaji.is_empty() {
                self.romaji.pop();
                return ImeAction::Consumed;
            }
            if !self.kana.is_empty() {
                self.kana.pop();
                return ImeAction::Consumed;
            }
            return ImeAction::PassThrough;
        }

        if is_enter {
            if self.converting {
                let chosen = self
                    .candidates
                    .get(self.cand_idx)
                    .cloned()
                    .unwrap_or_else(|| self.kana.clone());
                self.clear();
                return ImeAction::Commit(chosen);
            }
            if self.has_preedit() {
                self.flush_trailing_n();
                let committed = format!("{}{}", self.kana, self.romaji);
                self.clear();
                return ImeAction::Commit(committed);
            }
            return ImeAction::PassThrough;
        }

        if key_text == " " || is_tab {
            if !self.has_preedit() {
                return if key_text == " " {
                    ImeAction::Commit("　".to_string())
                } else {
                    ImeAction::PassThrough
                };
            }
            if !self.converting {
                self.flush_trailing_n();
                if !self.romaji.is_empty() {
                    self.kana.push_str(&self.romaji);
                    self.romaji.clear();
                }
                self.build_candidates();
                self.converting = true;
                self.cand_idx = 0;
            } else if !self.candidates.is_empty() {
                self.cand_idx = (self.cand_idx + 1) % self.candidates.len();
            }
            return ImeAction::Consumed;
        }

        // Number selection 1..=4 during conversion
        if self.converting && matches!(key_text, "1" | "2" | "3" | "4") {
            let offset = key_text.parse::<usize>().unwrap_or(1) - 1;
            let page_start = (self.cand_idx / 4) * 4;
            if let Some(chosen) = self.candidates.get(page_start + offset).cloned() {
                self.clear();
                return ImeAction::Commit(chosen);
            }
        }

        // Romaji ASCII letter or '-'
        if key_text.len() == 1 {
            let ch = key_text.chars().next().unwrap();
            if ch.is_ascii_alphabetic() || ch == '-' {
                let mut prefix_commit = String::new();
                if self.converting {
                    prefix_commit = self
                        .candidates
                        .get(self.cand_idx)
                        .cloned()
                        .unwrap_or_else(|| self.kana.clone());
                    self.clear();
                }
                self.push_romaji_char(ch.to_ascii_lowercase());
                return if prefix_commit.is_empty() {
                    ImeAction::Consumed
                } else {
                    ImeAction::Commit(prefix_commit)
                };
            }
            // Japanese punctuation shortcuts when IME is active
            let punct = match ch {
                '.' => Some("。"),
                ',' => Some("、"),
                '[' => Some("「"),
                ']' => Some("」"),
                '/' => Some("・"),
                _ => None,
            };
            if let Some(p) = punct {
                if self.converting {
                    let chosen = self
                        .candidates
                        .get(self.cand_idx)
                        .cloned()
                        .unwrap_or_else(|| self.kana.clone());
                    self.clear();
                    return ImeAction::Commit(format!("{chosen}{p}"));
                }
                if self.has_preedit() {
                    self.flush_trailing_n();
                    let out = format!("{}{}{}", self.kana, self.romaji, p);
                    self.clear();
                    return ImeAction::Commit(out);
                }
                return ImeAction::Commit(p.to_string());
            }
        }

        ImeAction::PassThrough
    }

    fn flush_trailing_n(&mut self) {
        if self.romaji == "n" {
            self.kana.push('ん');
            self.romaji.clear();
        }
    }

    fn push_romaji_char(&mut self, ch: char) {
        if ch == '-' && self.romaji.is_empty() {
            self.kana.push('ー');
            return;
        }
        self.romaji.push(ch);

        // Handle 'n' followed by non-vowel/non-y/non-n
        if self.romaji.len() == 2 && self.romaji.starts_with('n') {
            let second = self.romaji.chars().nth(1).unwrap();
            if second == 'n' {
                self.kana.push('ん');
                self.romaji.clear();
                return;
            }
            if !matches!(second, 'a' | 'i' | 'u' | 'e' | 'o' | 'y') {
                self.kana.push('ん');
                self.romaji.remove(0);
            }
        }

        // Handle double consonant (sokuon 'っ') except 'n'
        if self.romaji.len() == 2 {
            let bytes = self.romaji.as_bytes();
            if bytes[0] == bytes[1] && bytes[0] != b'n' && !is_vowel(bytes[0] as char) {
                self.kana.push('っ');
                self.romaji.remove(0);
            }
        }

        // Try matching longest romaji sequence
        if let Some(hira) = lookup_romaji(&self.romaji) {
            self.kana.push_str(hira);
            self.romaji.clear();
            return;
        }

        // If buffer gets too long without a match, drop oldest char as raw
        if self.romaji.len() >= 4 {
            let first = self.romaji.remove(0);
            self.kana.push(first);
            if let Some(hira) = lookup_romaji(&self.romaji) {
                self.kana.push_str(hira);
                self.romaji.clear();
            }
        }
    }

    fn build_candidates(&mut self) {
        let mut cands = Vec::new();
        if let Some(entries) = self.dict.get(&self.kana) {
            for e in entries {
                if !cands.contains(e) {
                    cands.push(e.clone());
                }
            }
        }
        let kata = hiragana_to_katakana(&self.kana);
        if !kata.is_empty() && !cands.contains(&kata) {
            cands.push(kata);
        }
        if !cands.contains(&self.kana) {
            cands.push(self.kana.clone());
        }
        self.candidates = cands;
    }
}

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'i' | 'u' | 'e' | 'o')
}

pub fn hiragana_to_katakana(s: &str) -> String {
    s.chars()
        .map(|c| match c as u32 {
            0x3041..=0x3096 => char::from_u32(c as u32 + 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn lookup_romaji(r: &str) -> Option<&'static str> {
    Some(match r {
        "a" => "あ", "i" => "い", "u" => "う", "e" => "え", "o" => "お",
        "ka" => "か", "ki" => "き", "ku" => "く", "ke" => "け", "ko" => "こ",
        "sa" => "さ", "si" => "し", "shi" => "し", "su" => "す", "se" => "せ", "so" => "そ",
        "ta" => "た", "ti" => "ち", "chi" => "ち", "tu" => "つ", "tsu" => "つ", "te" => "て", "to" => "と",
        "na" => "な", "ni" => "に", "nu" => "ぬ", "ne" => "ね", "no" => "の",
        "ha" => "は", "hi" => "ひ", "hu" => "ふ", "fu" => "ふ", "he" => "へ", "ho" => "ほ",
        "ma" => "ま", "mi" => "み", "mu" => "む", "me" => "め", "mo" => "も",
        "ya" => "や", "yu" => "ゆ", "yo" => "よ",
        "ra" => "ら", "ri" => "り", "ru" => "る", "re" => "れ", "ro" => "ろ",
        "wa" => "わ", "wi" => "うぃ", "we" => "うぇ", "wo" => "を",
        "ga" => "が", "gi" => "ぎ", "gu" => "ぐ", "ge" => "げ", "go" => "ご",
        "za" => "ざ", "zi" => "じ", "ji" => "じ", "zu" => "ず", "ze" => "ぜ", "zo" => "ぞ",
        "da" => "だ", "di" => "ぢ", "du" => "づ", "de" => "で", "do" => "ど",
        "ba" => "ば", "bi" => "び", "bu" => "ぶ", "be" => "べ", "bo" => "ぼ",
        "pa" => "ぱ", "pi" => "ぴ", "pu" => "ぷ", "pe" => "ぺ", "po" => "ぽ",
        "kya" => "きゃ", "kyu" => "きゅ", "kyo" => "きょ",
        "sya" => "しゃ", "sha" => "しゃ", "syu" => "しゅ", "shu" => "しゅ", "syo" => "しょ", "sho" => "しょ",
        "tya" => "ちゃ", "cha" => "ちゃ", "tyu" => "ちゅ", "chu" => "ちゅ", "tyo" => "ちょ", "cho" => "ちょ",
        "nya" => "にゃ", "nyu" => "にゅ", "nyo" => "にょ",
        "hya" => "ひゃ", "hyu" => "ひゅ", "hyo" => "ひょ",
        "mya" => "みゃ", "myu" => "みゅ", "myo" => "みょ",
        "rya" => "りゃ", "ryu" => "りゅ", "ryo" => "りょ",
        "gya" => "ぎゃ", "gyu" => "ぎゅ", "gyo" => "ぎょ",
        "zya" => "じゃ", "ja" => "じゃ", "jya" => "じゃ",
        "zyu" => "じゅ", "ju" => "じゅ", "jyu" => "じゅ",
        "zyo" => "じょ", "jo" => "じょ", "jyo" => "じょ",
        "bya" => "びゃ", "byu" => "びゅ", "byo" => "びょ",
        "pya" => "ぴゃ", "pyu" => "ぴゅ", "pyo" => "ぴょ",
        "fa" => "ふぁ", "fi" => "ふぃ", "fe" => "ふぇ", "fo" => "ふぉ",
        "va" => "ヴぁ", "vi" => "ヴぃ", "vu" => "ヴ", "ve" => "ヴぇ", "vo" => "ヴぉ",
        "la" => "ぁ", "li" => "ぃ", "lu" => "ぅ", "le" => "ぇ", "lo" => "ぉ",
        "xa" => "ぁ", "xi" => "ぃ", "xu" => "ぅ", "xe" => "ぇ", "xo" => "ぉ",
        "lya" => "ゃ", "lyu" => "ゅ", "lyo" => "ょ",
        "xya" => "ゃ", "xyu" => "ゅ", "xyo" => "ょ",
        "ltu" => "っ", "xtu" => "っ", "ltsu" => "っ",
        _ => return None,
    })
}

fn load_external_skk_dicts(dict: &mut HashMap<String, Vec<String>>) {
    let mut paths = vec![
        Path::new("/usr/share/skk/SKK-JISYO.S").to_path_buf(),
        Path::new("/usr/share/skk/SKK-JISYO.M").to_path_buf(),
        Path::new("/usr/share/skk/SKK-JISYO.L").to_path_buf(),
    ];
    if let Ok(home) = std::env::var("HOME") {
        paths.insert(0, Path::new(&home).join(".config/sorane-pocket/SKK-JISYO"));
        paths.insert(1, Path::new(&home).join(".config/sorane-pocket/SKK-JISYO.S"));
    }
    for path in paths {
        if let Ok(content) = std::fs::read_to_string(&path) {
            parse_skk_dict(&content, dict);
            break;
        }
    }
}

pub fn parse_skk_dict(content: &str, dict: &mut HashMap<String, Vec<String>>) {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') {
            continue;
        }
        let Some((key, rest)) = trimmed.split_once(' ') else {
            continue;
        };
        if !rest.starts_with('/') {
            continue;
        }
        let entry = dict.entry(key.to_string()).or_default();
        for cand in rest.split('/').filter(|s| !s.is_empty()) {
            let word = cand.split(';').next().unwrap_or(cand).trim();
            if !word.is_empty() && !entry.iter().any(|x| x == word) {
                entry.push(word.to_string());
            }
        }
    }
}

fn build_builtin_dict() -> HashMap<String, Vec<String>> {
    const CORE: &[(&str, &[&str])] = &[
        ("あい", &["愛", "相"]),
        ("あした", &["明日"]),
        ("あたらしい", &["新しい"]),
        ("あなた", &["貴方"]),
        ("あん", &["案"]),
        ("いい", &["良い"]),
        ("いか", &["以下"]),
        ("いがい", &["以外"]),
        ("いけん", &["意見"]),
        ("いじょう", &["以上"]),
        ("いち", &["一", "位置"]),
        ("いつ", &["何時"]),
        ("いま", &["今"]),
        ("いみ", &["意味"]),
        ("いる", &["居る", "要る"]),
        ("いれる", &["入れる"]),
        ("うえ", &["上"]),
        ("うけつけ", &["受付"]),
        ("うごく", &["動く"]),
        ("うち", &["内"]),
        ("うんよう", &["運用"]),
        ("えいぎょう", &["営業"]),
        ("えき", &["駅"]),
        ("えらぶ", &["選ぶ"]),
        ("えん", &["円"]),
        ("おおきい", &["大きい"]),
        ("おくる", &["送る"]),
        ("おこなう", &["行う"]),
        ("おわり", &["終わり"]),
        ("かい", &["回", "会"]),
        ("かいぎ", &["会議"]),
        ("かいけつ", &["解決"]),
        ("かいしゃ", &["会社"]),
        ("かいぜん", &["改善"]),
        ("かいてき", &["快適"]),
        ("かいとう", &["回答"]),
        ("かいはつ", &["開発"]),
        ("かく", &["書く", "各"]),
        ("かくにん", &["確認"]),
        ("かたち", &["形"]),
        ("かつどう", &["活動"]),
        ("かならず", &["必ず"]),
        ("かのう", &["可能"]),
        ("かみ", &["紙", "上"]),
        ("かんがえる", &["考える"]),
        ("かんけい", &["関係"]),
        ("かんじ", &["漢字", "感じ"]),
        ("かんぜん", &["完全"]),
        ("かんり", &["管理"]),
        ("き", &["気", "木", "期"]),
        ("きかく", &["企画"]),
        ("きかん", &["期間", "機関"]),
        ("きく", &["聞く"]),
        ("きじゅん", &["基準"]),
        ("きた", &["北", "来た"]),
        ("きのう", &["機能", "昨日"]),
        ("きほん", &["基本"]),
        ("きめる", &["決める"]),
        ("きゅう", &["九", "急"]),
        ("きょう", &["今日", "強"]),
        ("きょうゆう", &["共有"]),
        ("きょか", &["許可"]),
        ("きろく", &["記録"]),
        ("きんがく", &["金額"]),
        ("くに", &["国"]),
        ("くみあわせ", &["組み合わせ"]),
        ("くらべる", &["比べる"]),
        ("けいかく", &["計画"]),
        ("けいさん", &["計算"]),
        ("けっか", &["結果"]),
        ("けってい", &["決定"]),
        ("けん", &["件", "県"]),
        ("けんきゅう", &["研究"]),
        ("けんさく", &["検索"]),
        ("けんとう", &["検討"]),
        ("ご", &["五", "後"]),
        ("こうか", &["効果"]),
        ("こうぞう", &["構造"]),
        ("こう목", &["項目"]),
        ("こうもく", &["項目"]),
        ("こたえ", &["答え"]),
        ("こと", &["事"]),
        ("ことば", &["言葉"]),
        ("こじん", &["個人"]),
        ("こんかい", &["今回"]),
        ("こんご", &["今後"]),
        ("さい", &["再", "最"]),
        ("さいご", &["最後"]),
        ("さいしょ", &["最初"]),
        ("さいしん", &["最新"]),
        ("さくせい", &["作成"]),
        ("さくじょ", &["削除"]),
        ("さぎょう", &["作業"]),
        ("さん", &["三"]),
        ("さんこう", &["参考"]),
        ("し", &["四", "市", "氏"]),
        ("しかく", &["四角", "資格"]),
        ("じかん", &["時間"]),
        ("じぎょう", &["事業"]),
        ("しごと", &["仕事"]),
        ("しじ", &["指示"]),
        ("しすてむ", &["システム"]),
        ("した", &["下"]),
        ("しつもん", &["質問"]),
        ("してい", &["指定"]),
        ("じどう", &["自動"]),
        ("じぶん", &["自分"]),
        ("しめす", &["示す"]),
        ("しゃかい", &["社会"]),
        ("しゃしん", &["写真"]),
        ("しゅう", &["週"]),
        ("しゅうせい", &["修正"]),
        ("じゅうよう", &["重要"]),
        ("しゅうりょう", &["終了"]),
        ("しゅつりょく", &["出力"]),
        ("じゅんび", &["準備"]),
        ("しょうさい", &["詳細"]),
        ("しょうひん", &["商品"]),
        ("じょうきょう", &["状況"]),
        ("じょうけん", &["条件"]),
        ("じょうほう", &["情報"]),
        ("しょり", &["処理"]),
        ("しりょう", &["資料"]),
        ("しる", &["知る"]),
        ("しんき", &["新規"]),
        ("じんこう", &["人口"]),
        ("ず", &["図"]),
        ("すう", &["数"]),
        ("すうち", &["数値"]),
        ("すすむ", &["進む"]),
        ("すべて", &["全て"]),
        ("せいかく", &["正確"]),
        ("せいかつ", &["生活"]),
        ("せいさん", &["生産"]),
        ("せいせき", &["成績"]),
        ("せいと", &["生徒"]),
        ("せいひん", &["製品"]),
        ("せいり", &["整理"]),
        ("せかい", &["世界"]),
        ("せっけい", &["設計"]),
        ("せつめい", &["説明"]),
        ("せってい", &["設定"]),
        ("せんたく", &["選択"]),
        ("ぜんたい", &["全体"]),
        ("そうさ", &["操作"]),
        ("そうしん", &["送信"]),
        ("そしき", &["組織"]),
        ("そと", &["外"]),
        ("そのた", &["その他"]),
        ("たいおう", &["対応"]),
        ("たいしょう", &["対象"]),
        ("たいせつ", &["大切"]),
        ("だいたい", &["大体"]),
        ("たかい", &["高い"]),
        ("たしか", &["確か"]),
        ("ただしい", &["正しい"]),
        ("たて", &["縦"]),
        ("たんとう", &["担当"]),
        ("ちいさい", &["小さい"]),
        ("ちがい", &["違い"]),
        ("ちゅうい", &["注意"]),
        ("ちょうさ", &["調査"]),
        ("ついか", &["追加"]),
        ("つかう", &["使う"]),
        ("つぎ", &["次"]),
        ("つくる", &["作る"]),
        ("つたえる", &["伝える"]),
        ("ていあん", &["提案"]),
        ("ていしゅつ", &["提出"]),
        ("てきすと", &["テキスト"]),
        ("てきよう", &["適用"]),
        ("てすと", &["テスト"]),
        ("てん", &["点"]),
        ("でんわ", &["電話"]),
        ("とうろく", &["登録"]),
        ("とおる", &["通る"]),
        ("とき", &["時"]),
        ("とく", &["特"]),
        ("とじる", &["閉じる"]),
        ("とどく", &["届く"]),
        ("なか", &["中"]),
        ("ながい", &["長い"]),
        ("なまえ", &["名前"]),
        ("に", &["二"]),
        ("にち", &["日"]),
        ("にほん", &["日本"]),
        ("にほんご", &["日本語"]),
        ("にゅうりょく", &["入力"]),
        ("ねん", &["年"]),
        ("のうりょく", &["能力"]),
        ("のこる", &["残る"]),
        ("はい", &["はい", "倍"]),
        ("はじめる", &["始める"]),
        ("はっぴょう", &["発表"]),
        ("はなし", &["話"]),
        ("はやい", &["早い", "速い"]),
        ("はんい", &["範囲"]),
        ("ひ", &["日", "比"]),
        ("ひかく", &["比較"]),
        ("ひつよう", &["必要"]),
        ("ひと", &["人"]),
        ("ひょう", &["表"]),
        ("ひょうか", &["評価"]),
        ("ひょうじ", &["表示"]),
        ("ひらく", &["開く"]),
        ("ぶ", &["部"]),
        ("ふえる", &["増える"]),
        ("ふくむ", &["含む"]),
        ("ふつう", &["普通"]),
        ("ぶん", &["文", "分"]),
        ("ぶんしょ", &["文書"]),
        ("ぶんせき", &["分析"]),
        ("へいせい", &["平成"]),
        ("へらす", &["減らす"]),
        ("へんかん", &["変換"]),
        ("へんこう", &["変更"]),
        ("へんしゅう", &["編集"]),
        ("ほう", &["方", "法"]),
        ("ほうこく", &["報告"]),
        ("ほうほう", &["方法"]),
        ("ほか", &["他"]),
        ("ほぞん", &["保存"]),
        ("ほん", &["本"]),
        ("ほんじつ", &["本日"]),
        ("まえ", &["前"]),
        ("まとめる", &["纏める"]),
        ("みぎ", &["右"]),
        ("みじかい", &["短い"]),
        ("みつかる", &["見つかる"]),
        ("みる", &["見る"]),
        ("むずかしい", &["難しい"]),
        ("めい", &["名"]),
        ("めも", &["メモ"]),
        ("もくひょう", &["目標"]),
        ("もじ", &["文字"]),
        ("もつ", &["持つ"]),
        ("もと", &["元", "基"]),
        ("もの", &["物"]),
        ("もんだい", &["問題"]),
        ("やく", &["約", "訳"]),
        ("やすい", &["安い"]),
        ("やすみ", &["休み"]),
        ("やま", &["山"]),
        ("ゆいごん", &["遺言"]),
        ("よう", &["用", "要"]),
        ("ようけん", &["要件"]),
        ("よこ", &["横"]),
        ("よさん", &["予算"]),
        ("よてい", &["予定"]),
        ("よむ", &["読む"]),
        ("りゆう", &["理由"]),
        ("りよう", &["利用"]),
        ("りょう", &["量"]),
        ("れんらく", &["連絡"]),
        ("わける", &["分ける"]),
        ("わたし", &["私"]),
    ];

    let mut map: HashMap<String, Vec<String>> = HashMap::with_capacity(CORE.len());
    for &(k, vals) in CORE {
        map.insert(k.to_string(), vals.iter().map(|s| (*s).to_string()).collect());
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romaji_to_hiragana_handles_sokuon_and_n() {
        let mut ime = MicroIme::new();
        ime.toggle();
        for ch in ["k", "a", "t", "t", "a"] {
            ime.handle_key(ch, false, false, false, false);
        }
        assert_eq!(ime.kana, "かった");

        ime.clear();
        for ch in ["n", "i", "h", "o", "n", "g", "o"] {
            ime.handle_key(ch, false, false, false, false);
        }
        assert_eq!(ime.kana, "にほんご");
    }

    #[test]
    fn kanji_conversion_and_number_selection() {
        let mut ime = MicroIme::new();
        ime.toggle();
        for ch in ["h", "e", "n", "k", "a", "n"] {
            ime.handle_key(ch, false, false, false, false);
        }
        assert_eq!(
            ime.handle_key(" ", false, false, false, false),
            ImeAction::Consumed
        );
        assert!(ime.converting);
        assert!(ime.footer_bar().unwrap().contains("1:変換"));

        assert_eq!(
            ime.handle_key("1", false, false, false, false),
            ImeAction::Commit("変換".to_string())
        );
        assert!(!ime.has_preedit());
    }

    #[test]
    fn skk_dict_parser_loads_entries() {
        let mut dict = HashMap::new();
        parse_skk_dict("; comment\nきょう /今日/京;capital/\n", &mut dict);
        assert_eq!(dict.get("きょう").unwrap(), &vec!["今日".to_string(), "京".to_string()]);
    }
}
