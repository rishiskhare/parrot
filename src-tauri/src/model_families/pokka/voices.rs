//! Pokka's voices, as `voices/voices.json` in bgub/pokka lists them.

use crate::model_families::VoiceGender::{self, Female, Male};

pub struct PokkaVoice {
    /// What Pokka calls it, also in its file name.
    pub id: &'static str,
    /// The speaker or recordings it comes from.
    pub name: &'static str,
    /// BCP 47 tag of its language, with a region only for the accents that
    /// Pokka reads differently.
    pub language: &'static str,
    pub gender: VoiceGender,
    pub sha256: &'static str,
}

impl PokkaVoice {
    /// Its file in the model directory, where Pokka's library looks for it.
    pub fn filename(&self) -> String {
        format!("voices/presets/{}.safetensors", self.id)
    }
}

const fn voice(
    id: &'static str,
    name: &'static str,
    language: &'static str,
    gender: VoiceGender,
    sha256: &'static str,
) -> PokkaVoice {
    PokkaVoice {
        id,
        name,
        language,
        gender,
        sha256,
    }
}

/// The voices of both models, each language's default first.
#[rustfmt::skip]
pub const VOICES: &[PokkaVoice] = &[
    voice("en-us-f", "Kyutai 3973", "en-US", Female, "be449ded6dae9556589dde9accdc56328596982e68df619246ee73a526fd2989"),
    voice("en-us-f2", "VCTK 339", "en-US", Female, "b47676c4fb205cb32ae8b869f8787d30d54c2ded50cd62e2a0730eb6b257ab5a"),
    voice("en-us-m", "LibriSpeech 5105", "en-US", Male, "c6087d75fbc9541d9a7697be533c83bc1f32cb2960104d879ecab9a6cdc207f5"),
    voice("en-us-m2", "VCTK 363", "en-US", Male, "602350dde103ab48ba053445220bbbf92c23f1a3854cf4f312ee56c93b738247"),
    voice("en-gb-m", "VCTK 226", "en-GB", Male, "4c4d727291d330dc415f79d0b247a0d00ca6677477eb75eb9fc30677f5159f1f"),
    voice("en-gb-f", "VCTK 229", "en-GB", Female, "a751f195ef83bce4785d766a00def0a60134a8dc4699115de21ad01098ae3497"),
    voice("en-gb-m2", "Stuart Bell", "en-GB", Male, "151a3a720d9350896836b28ef1ecafd3e61956b8bc072d43d31fbe1b6c9925b1"),
    voice("en-gb-m3", "Hi-Fi TTS 9017", "en-GB", Male, "bf5104d9a2a7984f06797330b73848f049da648324b34b21afc5704e338b7d2c"),
    voice("en-au-m", "VCTK 374", "en-AU", Male, "55945123010e36f855275dfdda94ac04ca15f609497daad2ef555a25b3fef396"),
    voice("en-intl-f", "Kyutai 4b70", "en-US", Female, "46e70765937a0d45d8a5e59133f45fec5f53676e48c603828c97f83a7b5c13b8"),
    voice("en-intl-m", "Kyutai Jeffrey", "en-US", Male, "2882f57827e82754390c290779cac03889acde3407a97132f44e582796eab0b5"),
    voice("fr", "SIWIS", "fr", Female, "a58e1569d61615b6ee6ae48aa056803d665b25b8410e0bbcf7aaa403a100d006"),
    voice("de", "Thorsten", "de", Male, "ae3b7cd063d6e46017d70959df4f44ddc490850fa3519c76105e3f3490f08949"),
    voice("es", "FLEURS 1540", "es", Female, "287ce6401fcf41cd360a6396a89200ef327c99a036b8200f37f299bf1df0113c"),
    voice("es-m", "FLEURS 1551", "es", Male, "9ab9640f3fac9adf05f9907c8b01f0c81a928f1fac09db6e4378f669cabfc6f1"),
    voice("it", "FLEURS 1587", "it", Female, "679f524fe0769eb3428b3fc3ad2fe53ce3591c514bb44804a65a704597390140"),
    voice("pt", "FLEURS 1516", "pt", Male, "aa40e47ef166b881b024610d92178f53052787a0915748ae0533231f1c4d0fee"),
    voice("ru", "FLEURS 1564", "ru", Male, "dfd2c49b874690cab695c092841577facddf1063d36a2c009642852f34d17783"),
    voice("ru-f", "FLEURS 1597", "ru", Female, "2f5ef3e780ac2237c9b8bbee7a078979db67bf267f956a0d16363f615a2fd3c6"),
    voice("ar", "FLEURS 1555", "ar", Female, "7cd2e8bf1fd64ee7e47c80219743727228f167bb92a3137eaad19eb292c3b87d"),
    voice("zh", "AISHELL-3", "zh", Female, "ac9671f4f53fc58dc59d0d48b495043d9fea882678dc3a10547a15b78a501b2f"),
    voice("ja", "FLEURS 1615", "ja", Male, "8f2c217fc7eee69649d3f1cc82cb0aa01ac18f4c01e96ca7f800b06b128bdce1"),
    voice("ja-f", "Lux", "ja", Female, "5329c32d0710a25a4c457f90adb0cb001a443514fc9cad785f3f3724ceac2c0f"),
    voice("ko", "FLEURS 1574", "ko", Male, "25680205d3c3cdc4ff418db7b933719a036a5147e675441df437c59316688881"),
    voice("ko-f", "FLEURS 1572", "ko", Female, "92e967f29a475d6794d9d37f1828f2fa189dc04b0da66957182defb7d3fd5459"),
    voice("hi", "SYSPIN", "hi", Female, "143362e6ece2635639f54adcc57bd1920c9fe2497087d3bccb70d70b7a67762b"),
    voice("hi-m", "SYSPIN", "hi", Male, "e64ce90eedf07c4950ccc3dd25dc087e1619e18a4f05e0ba82c3fad12e0a6d56"),
    voice("cs", "Audiobooks b02", "cs", Female, "5d13434450fb7aec5ecc6e247b5f42595e785e9e1e0914864de981dba593e779"),
    voice("uk", "OpenTTS", "uk", Female, "535c1d68a21f67aa22550fc5009871597b36f57b7b258ac15d2e036ee54f4099"),
    voice("fa", "Mana", "fa", Female, "a833a0831d6aead58444c5a7dd1129a2ea5dec3543ac988719a14bff5df32ee4"),
];

/// The voices of the languages that Pokka Mini doesn't speak.
#[rustfmt::skip]
pub const FULL_MODEL_VOICES: &[PokkaVoice] = &[
    voice("tr", "FLEURS 1571", "tr", Male, "ba19b2061113bbd51a2b43376e2fa894689860182e1cb1ccee1afc486ae7a489"),
    voice("id", "FLEURS 1792", "id", Male, "31543bb7c389cdcb39120674329ab41b85207ad49d97db08fb5eaae747d43d92"),
    voice("pl", "FLEURS 1634", "pl", Male, "94f32d073c1318cba8c482df269284af08f12d7a76bcaef3cd76ba8fc32d79fa"),
    voice("nl", "FLEURS 1597", "nl", Male, "21e470b7c00ca2e3fb3f404b6dec0b0f18bc832b3d64ebe9a07fe78f78542fee"),
    voice("vi", "FLEURS 1559", "vi", Male, "76122734ab24c52a1baed597fddade3b72751a80833299bcd87c3ea4137668d3"),
    voice("yue", "FLEURS 1608", "yue", Male, "3e286f38d1dd35591308b836ae2c426315869beb2e17f8c6e98ae20e3f5286af"),
    voice("sv", "FLEURS 1597", "sv", Male, "1b28c02c1fd12fdf1276fa3813e3837e4fac8ae57c21c30bf43403800e925bd9"),
    voice("ur", "FLEURS 1594", "ur", Female, "f74030d1a6c9b0f2addc87031c11de1fa15acb385b73e58d6ee51eb582491565"),
    voice("th", "FLEURS 1522", "th", Female, "faf329f46ea5a6761db492c095761f9ee17e62ce8ed97354315558c117c3a12b"),
    voice("bn", "Rasa", "bn", Female, "28af1a02da5e5cf2c6cd9dde54934e20f727be27a8957d07ad41c0701e758c4e"),
];
