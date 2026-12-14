# Todo
* consider using small buffer optimization in iterators
* consider generating `Container` also
  * generate a field for each object container, instead of a list of `Box<dyn ObjectContainer>`
  * this may make the duplicate object type check of `Container::new` a compile error

* choose archetype or object

* be able to work on structs with unnamed fields
