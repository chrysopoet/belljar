//! Recover call observations from an exclusive fresh layer and its immutable image.
use poet_vm::{Outcome, World, call::Files};
use poet_vm_image::layer::LayerView;
use poet_vm_layer::{MappedImage, read_layer_file};

/// Inspect before releasing the call's files. A resumed layer could include
/// earlier writes. Composed images and clones also need separate accounting.
/// Never substitute an empty count on failure.
pub fn files(world: &World, outcome: &Outcome) -> Option<Files> {
    if world.resume_layer
        || world.base.is_some()
        || !world.shared.is_empty()
        || world.clone_of.is_some()
    {
        return None;
    }
    let mapped = MappedImage::open(world.image.as_ref()?).ok()?;
    let image = mapped.image();
    image.verify().ok()?;
    let bytes = read_layer_file(world.layer.as_ref()?).ok()?;
    let view = LayerView::open(&bytes, &image).ok()?;
    view.verify().ok()?;
    let mut count = 0;
    view.changes(&mut |_, _| count += 1).ok()?;
    Some(Files::new(outcome, image.digest(), Some(count)))
}
