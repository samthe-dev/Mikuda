//! The voice files that differ by system: Whisper's program and the
//! sherpa-onnx library, from each project's own release for this system.
//! The model files are the same everywhere and live with the voice code.

/// Whisper's program, as it is named in its archive.
#[cfg(windows)]
pub const WHISPER: &str = "whisper-server.exe";
#[cfg(not(windows))]
pub const WHISPER: &str = "whisper-server";

/// The sherpa-onnx library, as it is named in its archive.
#[cfg(windows)]
pub const LIBRARY: &str = "sherpa-onnx-c-api.dll";
#[cfg(not(windows))]
pub const LIBRARY: &str = "libsherpa-onnx-c-api.so";

/// One archive to fetch and unpack.
pub struct Archive {
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    /// The folder inside the archive the files sit in.
    pub inside: &'static str,
    pub files: &'static [&'static str],
}

#[cfg(not(target_os = "linux"))]
pub const WHISPER_ARCHIVE: Archive = Archive {
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip",
    size: 9_168_428,
    sha256: "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
    inside: "Release",
    files: &[
        "ggml.dll",
        "ggml-base.dll",
        "ggml-cpu-alderlake.dll",
        "ggml-cpu-cannonlake.dll",
        "ggml-cpu-cascadelake.dll",
        "ggml-cpu-haswell.dll",
        "ggml-cpu-icelake.dll",
        "ggml-cpu-sandybridge.dll",
        "ggml-cpu-skylakex.dll",
        "ggml-cpu-sse42.dll",
        "ggml-cpu-x64.dll",
        "whisper.dll",
        WHISPER,
    ],
};

#[cfg(target_os = "linux")]
pub const WHISPER_ARCHIVE: Archive = Archive {
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-ubuntu-x64.tar.gz",
    size: 10_413_708,
    sha256: "a6199027fe5b4239c84171d2bca4c0ff44ec86a515494d5a39b237b212d429bd",
    inside: "whisper-bin-ubuntu-x64",
    files: &[
        "libggml.so",
        "libggml.so.1",
        "libggml.so.1.0.0",
        "libggml-base.so",
        "libggml-base.so.1",
        "libggml-base.so.1.0.0",
        "libggml-cpu-alderlake.so",
        "libggml-cpu-cannonlake.so",
        "libggml-cpu-cascadelake.so",
        "libggml-cpu-cooperlake.so",
        "libggml-cpu-haswell.so",
        "libggml-cpu-icelake.so",
        "libggml-cpu-ivybridge.so",
        "libggml-cpu-piledriver.so",
        "libggml-cpu-sandybridge.so",
        "libggml-cpu-sapphirerapids.so",
        "libggml-cpu-skylakex.so",
        "libggml-cpu-sse42.so",
        "libggml-cpu-x64.so",
        "libggml-cpu-zen4.so",
        "libwhisper.so",
        "libwhisper.so.1",
        "libwhisper.so.1.9.6",
        WHISPER,
    ],
};

#[cfg(not(target_os = "linux"))]
pub const SHERPA_ARCHIVE: Archive = Archive {
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/sherpa-onnx-v2.0.4-win-x64-shared-MD-Release.tar.bz2",
    size: 28_718_737,
    sha256: "5a1ad01f99cc4ccb4dfd2078d55bd96a3b22b369e9c55d293202f5851919a84a",
    inside: "sherpa-onnx-v2.0.4-win-x64-shared-MD-Release/lib",
    files: &[
        "onnxruntime.dll",
        "onnxruntime_providers_shared.dll",
        LIBRARY,
    ],
};

#[cfg(target_os = "linux")]
pub const SHERPA_ARCHIVE: Archive = Archive {
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/sherpa-onnx-v2.0.4-linux-x64-shared-lib.tar.bz2",
    size: 10_803_890,
    sha256: "aa6c181dc00285bb56ad0c9d7dcce77e536d44e265f96cb87da29cc8761ab242",
    inside: "sherpa-onnx-v2.0.4-linux-x64-shared-lib/lib",
    files: &["libonnxruntime.so", LIBRARY],
};
