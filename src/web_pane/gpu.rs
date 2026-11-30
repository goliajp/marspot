//! The textures a web pane's page is drawn into: render targets of the
//! compositor thread that the window's frame samples.  They live in GPU
//! memory; nothing of the content process is drawn from them directly.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::{
    MTLCommandQueue, MTLDevice, MTLPixelFormat, MTLStorageMode, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};

pub type Device = Retained<ProtocolObject<dyn MTLDevice>>;
pub type Queue = Retained<ProtocolObject<dyn MTLCommandQueue>>;

/// One page picture, `width` by `height` device pixels.
#[derive(Clone)]
pub struct Texture {
    texture: Retained<ProtocolObject<dyn MTLTexture>>,
}

// SAFETY: Metal resources may be used from any thread; which side draws
// into a texture when is the compositor thread's protocol with the frame
unsafe impl Send for Texture {}
// SAFETY: as above; only immutable Metal calls are made through it
unsafe impl Sync for Texture {}

impl Texture {
    pub fn texture(&self) -> &ProtocolObject<dyn MTLTexture> {
        &self.texture
    }

    /// The texture as the compositor's raw object pointer.
    pub fn raw(&self) -> *mut c_void {
        Retained::as_ptr(&self.texture) as *mut c_void
    }
}

/// A target to draw a page into and sample from: BGRA8, premultiplied,
/// private to the GPU.
pub fn target(device: &ProtocolObject<dyn MTLDevice>, width: u32, height: u32) -> Result<Texture, String> {
    // SAFETY: plain descriptor constructor
    let desc = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            MTLPixelFormat::BGRA8Unorm,
            width as usize,
            height as usize,
            false,
        )
    };
    desc.setUsage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
    desc.setStorageMode(MTLStorageMode::Private);
    let texture = device.newTextureWithDescriptor(&desc).ok_or("Metal made no page texture")?;
    Ok(Texture { texture })
}
