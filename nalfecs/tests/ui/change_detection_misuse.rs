pub struct Pos(pub u32);

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    #[track_changes(always)]
    pos: Pos,
}

fn main() {
    let _ = nalfecs::type_descriptors!(<changed mut Pos>);
    let _ = nalfecs::type_descriptors!(<?changed Pos>);
    let _ = nalfecs::type_descriptors!(<track Pos>);
}

fn get(view: &mut nalfecs::ComponentView<'_, nalfecs::component_list!(<Pos>)>, index: nalfecs::ObjectIndex) {
    let _ = nalfecs::container_get!(<changed Pos>, view, index);
}

fn added(view: &mut nalfecs::ComponentView<'_, nalfecs::component_list!(<Pos>)>, index: nalfecs::ObjectIndex) {
    let _ = nalfecs::container_get!(<added, Pos>, view, index);
    let _ = nalfecs::type_descriptors!(<added, Pos, added>);
}
