use nalfecs::{
    Container, Object, ObjectIndex, ObjectRemovals, ObjectTypeNotStored, TaskGuard,
    component_types, components,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position(i32);

#[nalfecs::object]
pub struct Enemy {
    position: Position,
}

#[nalfecs::object]
pub struct Rock {
    position: Position,
}

/// An object type that no container of these tests stores.
#[nalfecs::object]
pub struct Ghost {
    position: Position,
}

fn container() -> Container {
    Container::builder()
        .with_container_of::<Enemy>()
        .with_container_of::<Rock>()
        .build()
}

fn add<T: Object>(container: &Container, object: T) -> ObjectIndex<T> {
    let mut guard = TaskGuard::new();
    container
        .add_blocking(&mut guard, object)
        .expect("the container stores this object type")
}

fn enemy(seed: i32) -> Enemy {
    Enemy {
        position: Position(seed),
    }
}

fn rock(seed: i32) -> Rock {
    Rock {
        position: Position(seed),
    }
}

/// Removes the objects in the order given.
fn remove<T: Object>(container: &Container, indices: &[ObjectIndex<T>]) {
    let mut guard = TaskGuard::new();
    for index in indices {
        container.remove_later(&guard, *index);
    }
    container.apply_pending_blocking(&mut guard);
}

/// The indices of the objects that `removals` has received since it was drained.
fn drained<T>(removals: &mut ObjectRemovals<T>) -> Vec<ObjectIndex<T>> {
    removals.drain().map(|removed| removed.index()).collect()
}

#[test]
fn a_subscriber_receives_the_removed_objects_in_the_order_of_their_removal() {
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let mut removals = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");

    assert_eq!(drained(&mut removals), []);

    remove(&container, &[enemies[2], enemies[0]]);
    assert_eq!(drained(&mut removals), [enemies[2], enemies[0]]);
}

#[test]
fn what_is_drained_is_not_received_again() {
    let container = container();
    let enemies = [1, 2].map(|seed| add(&container, enemy(seed)));
    let mut removals = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");

    remove(&container, &[enemies[0]]);
    assert_eq!(drained(&mut removals), [enemies[0]]);
    assert_eq!(drained(&mut removals), []);

    remove(&container, &[enemies[1]]);
    assert_eq!(drained(&mut removals), [enemies[1]]);
}

#[test]
fn the_removals_that_a_drain_is_not_asked_for_are_dropped() {
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let mut removals = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");

    remove(&container, &enemies[..2]);
    let first = removals.drain().next().map(|removed| removed.index());
    assert_eq!(first, Some(enemies[0]));

    remove(&container, &enemies[2..]);
    assert_eq!(drained(&mut removals), [enemies[2]]);
}

#[test]
fn a_removal_before_the_subscription_is_not_received() {
    let container = container();
    let enemies = [1, 2].map(|seed| add(&container, enemy(seed)));

    remove(&container, &[enemies[0]]);
    let mut removals = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");
    remove(&container, &[enemies[1]]);

    assert_eq!(drained(&mut removals), [enemies[1]]);
}

#[test]
fn a_subscriber_receives_the_objects_of_its_object_type_only() {
    let container = container();
    let enemy = add(&container, enemy(1));
    let rock = add(&container, rock(2));
    let mut removed_enemies = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");
    let mut removed_rocks = container
        .subscribe_to_removals_of::<Rock>()
        .expect("the container stores rocks");

    remove(&container, &[rock]);
    assert_eq!(drained(&mut removed_enemies), []);
    assert_eq!(drained(&mut removed_rocks), [rock]);

    remove(&container, &[enemy]);
    assert_eq!(drained(&mut removed_enemies), [enemy]);
    assert_eq!(drained(&mut removed_rocks), []);
}

#[test]
fn every_subscriber_receives_each_removal() {
    let container = container();
    let enemies = [1, 2].map(|seed| add(&container, enemy(seed)));
    let mut first = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");
    let mut second = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");

    remove(&container, &enemies);

    assert_eq!(drained(&mut first), enemies);
    assert_eq!(drained(&mut second), enemies);
}

#[test]
fn a_dropped_receiver_ends_its_subscription_only() {
    let container = container();
    let enemies = [1, 2, 3].map(|seed| add(&container, enemy(seed)));
    let dropped = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");
    let mut kept = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");

    remove(&container, &[enemies[0]]);
    drop(dropped);
    remove(&container, &[enemies[1]]);
    assert_eq!(drained(&mut kept), [enemies[0], enemies[1]]);

    // With no subscriber left, removals go on as before.
    drop(kept);
    remove(&container, &[enemies[2]]);
    let mut again = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");
    assert_eq!(drained(&mut again), []);
}

#[test]
fn an_object_that_is_removed_twice_is_received_once() {
    let container = container();
    let enemy = add(&container, enemy(1));
    let mut removals = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");

    remove(&container, &[enemy, enemy]);
    remove(&container, &[enemy]);

    assert_eq!(drained(&mut removals), [enemy]);
}

#[test]
fn a_removal_that_is_queued_in_a_session_is_received_once_it_is_applied() {
    let mut guard = TaskGuard::new();
    let container = container();
    let enemy = add(&container, enemy(1));
    let mut removals = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");
    let descriptor = container.view_descriptor(component_types!(Position));

    {
        let session = container.enter_blocking(&mut guard, &descriptor);
        session
            .views()
            .for_each(|index, components!(_position)| session.remove_later(index));
        // The enemy is still there, and so nothing is received.
        assert_eq!(drained(&mut removals), []);
    }
    container.apply_pending_blocking(&mut guard);

    assert_eq!(drained(&mut removals), [enemy]);
}

#[test]
fn a_receiver_can_be_drained_on_another_thread() {
    fn assert_send<T: Send>() {}
    assert_send::<ObjectRemovals<Enemy>>();

    let container = container();
    let enemies = [1, 2].map(|seed| add(&container, enemy(seed)));
    let mut removals = container
        .subscribe_to_removals_of::<Enemy>()
        .expect("the container stores enemies");

    remove(&container, &enemies);
    let received = std::thread::spawn(move || drained(&mut removals))
        .join()
        .expect("the receiving thread panicked");

    assert_eq!(received, enemies);
}

#[test]
fn subscribing_fails_for_an_object_type_the_container_does_not_store() {
    let container = container();

    let error: ObjectTypeNotStored = match container.subscribe_to_removals_of::<Ghost>() {
        Ok(_removals) => panic!("the container stores no ghosts"),
        Err(error) => error,
    };
    assert!(error.object_type().ends_with("Ghost"));
}
