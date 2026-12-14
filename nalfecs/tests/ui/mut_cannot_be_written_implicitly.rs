// A tracked component is written only through `Mut::change` and `Mut::set`,
// which record the change: `Mut` must not hand out `&mut` implicitly.

pub struct Pos(pub u32);

#[nalfecs::object(container_name = "BallContainer")]
pub struct Ball {
    #[track_changes]
    pos: Pos,
}

fn write(view: &mut nalfecs::ComponentView<'_, nalfecs::component_list!(<track mut Pos>)>) {
    for (_, mut pos) in nalfecs::container_iter!(<track mut Pos>, view) {
        pos.0 += 1;
        *pos = Pos(0);
        let _: &mut Pos = &mut pos;
    }
}

fn main() {}
