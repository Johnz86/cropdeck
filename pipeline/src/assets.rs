#[derive(Debug, PartialEq, Eq)]
pub struct ModelAsset {
    pub name: &'static str,
    pub relative_path: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size_bytes: u64,
}

pub(crate) static U2NETP: ModelAsset = ModelAsset {
    name: "u2netp",
    relative_path: "segmenters/u2netp.onnx",
    url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx",
    sha256: "309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8",
    size_bytes: 4_574_861,
};

pub(crate) static ISNET_ANIME: ModelAsset = ModelAsset {
    name: "isnet-anime",
    relative_path: "segmenters/isnet-anime.onnx",
    url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/isnet-anime.onnx",
    sha256: "f15622d853e8260172812b657053460e20806f04b9e05147d49af7bed31a6e99",
    size_bytes: 176_069_933,
};

pub(crate) static ISNET_GENERAL: ModelAsset = ModelAsset {
    name: "isnet-general-use",
    relative_path: "segmenters/isnet-general-use.onnx",
    url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/isnet-general-use.onnx",
    sha256: "60920e99c45464f2ba57bee2ad08c919a52bbf852739e96947fbb4358c0d964a",
    size_bytes: 178_648_008,
};

pub(crate) static BIREFNET_LITE: ModelAsset = ModelAsset {
    name: "birefnet-lite",
    relative_path: "segmenters/birefnet-lite.onnx",
    url: "https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/resolve/main/onnx/model.onnx",
    sha256: "5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333",
    size_bytes: 224_005_088,
};

pub(crate) static REALESR_ANIMEVIDEOV3_X4: ModelAsset = ModelAsset {
    name: "realesr-animevideov3-x4",
    relative_path: "upscalers/realesr-animevideov3-x4.onnx",
    url: "https://huggingface.co/skillsafe-ai/realesr-animevideov3/resolve/main/model.onnx",
    sha256: "78baa685a1a92cac6e14ab2af2a8ad0ef56fa48629563b1414e3a7acc54d86e2",
    size_bytes: 2_492_908,
};

pub(crate) static REALESR_GENERAL_X4V3: ModelAsset = ModelAsset {
    name: "realesr-general-x4v3",
    relative_path: "upscalers/realesr-general-x4v3.onnx",
    url: "https://huggingface.co/CoderViking/realesr-general-x4v3-onnx/resolve/main/realesr-general-x4v3.onnx",
    sha256: "1940a93ee08283a0a7286183186357b1688fe9fa8ede74604b424586aaddf112",
    size_bytes: 4_866_417,
};

pub(crate) static DEPTH_ANYTHING_V2_SMALL: ModelAsset = ModelAsset {
    name: "depth-anything-v2-small",
    relative_path: "depth/depth-anything-v2-small.onnx",
    url: "https://huggingface.co/onnx-community/depth-anything-v2-small/resolve/main/onnx/model.onnx",
    sha256: "afb6a5c28f3b6bf1618c6e43f02073ef9dfdc70e937502d51603e57b0a1df10c",
    size_bytes: 99_060_839,
};

pub static ALL_ASSETS: &[&ModelAsset] = &[
    &U2NETP,
    &ISNET_ANIME,
    &ISNET_GENERAL,
    &BIREFNET_LITE,
    &REALESR_ANIMEVIDEOV3_X4,
    &REALESR_GENERAL_X4V3,
    &DEPTH_ANYTHING_V2_SMALL,
];
