//! Pictures of text for the tests of reading them.

use objc2::AnyThread;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSGraphicsContext, NSRectFill,
    NSStringDrawing,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

/// Black on white: each text with its size and where its top left is.
pub fn drawn(width: usize, height: usize, texts: &[(&str, f64, f64, f64)]) -> Vec<u8> {
    autoreleasepool(|_| {
        // SAFETY: no planes of ours: the picture has memory of its own.
        let picture = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(), std::ptr::null_mut(), width as isize, height as isize,
                8, 4, true, false, NSDeviceRGBColorSpace, 0, 0)
        }
        .unwrap();
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&picture).unwrap();
        NSGraphicsContext::setCurrentContext(Some(&context));
        NSColor::whiteColor().set();
        let size = NSSize::new(width as f64, height as f64);
        NSRectFill(NSRect::new(NSPoint::ZERO, size));
        for &(text, points, x, y) in texts {
            let font = NSFont::systemFontOfSize(points);
            let text = NSString::from_str(text);
            // SAFETY: constants of the framework's; a font and a colour are what they name.
            unsafe {
                let looks = NSDictionary::from_slices(
                    &[NSFontAttributeName, NSForegroundColorAttributeName],
                    &[font.as_ref(), NSColor::blackColor().as_ref()],
                );
                let tall = text.sizeWithAttributes(Some(&looks)).height;
                let at = NSPoint::new(x, height as f64 - y - tall);
                text.drawAtPoint_withAttributes(at, Some(&looks));
            }
        }
        NSGraphicsContext::setCurrentContext(None);
        // SAFETY: no properties.
        unsafe {
            picture.representationUsingType_properties(
                NSBitmapImageFileType::PNG,
                &NSDictionary::new(),
            )
        }
        .unwrap()
        .to_vec()
    })
}
