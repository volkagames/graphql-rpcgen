//! Semantic validation: every rule from the spec gets a positive or negative case.

#![allow(
    clippy::panic_in_result_fn,
    reason = "a test asserts, and returns `Result` only to use `?` on its setup"
)]

/// What a test body answers with: the first failure ends it, carrying the
/// message of whatever actually went wrong rather than a fixed one.
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

use graphql_rpcgen::ir::{ApiType, OperationKind, Tagging, TypeRef};

/// Minimal preamble so each case only states what it is testing.
const PRELUDE: &str = r#"
scalar UUID
scalar DateTime
scalar JSON

enum ErrorCode {
  invalid_body
  internal_error
  same
  x
  not_listed
}
"#;

fn compile(body: &str) -> Result<graphql_rpcgen::ir::Api, String> {
    graphql_rpcgen::compile_str(&format!("{PRELUDE}{body}")).map_err(|e| e.to_string())
}

fn expect_error(body: &str) -> TestResult<String> {
    match compile(body) {
        Ok(_) => Err("expected a compile error, but compilation succeeded".into()),
        Err(e) => Ok(e),
    }
}

/// `@throws` names registry codes, so an unlisted one must be rejected.
#[test]
fn unknown_error_code_in_throws_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query @throws(codes: ["never_registered"])
}
"#,
    )?;
    assert!(e.contains("is not listed in `ErrorCode`"), "{e}");
    Ok(())
}

#[test]
fn duplicate_code_in_throws_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query @throws(codes: ["same", "same"])
}
"#,
    )?;
    assert!(e.contains("lists `same` twice"), "{e}");
    Ok(())
}

#[test]
fn valid_service_compiles() -> TestResult {
    let api = compile(
        r#"
input GetUserInput { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(input: GetUserInput!): User! @query
}
"#,
    )?;

    assert_eq!(api.services.len(), 1);
    let op = &api.services[0].operations[0];
    assert_eq!(op.path, "/rpc/users/get");
    assert_eq!(op.operation_id, "users_get");
    assert_eq!(op.kind, OperationKind::Query);
    Ok(())
}

#[test]
fn unknown_type_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type User { id: UUID! missing: NoSuchType! }
"#,
    )?;
    assert!(e.contains("unknown type `NoSuchType`"), "{e}");
    Ok(())
}

#[test]
fn duplicate_type_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type User { id: UUID! }
type User { id: UUID! }
"#,
    )?;
    assert!(e.contains("duplicate type `User`"), "{e}");
    Ok(())
}

#[test]
fn duplicate_rpc_path_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query
  other(input: I!): User! @query @rpc(path: "/rpc/users/get")
}
"#,
    )?;
    assert!(e.contains("duplicate RPC path `/rpc/users/get`"), "{e}");
    Ok(())
}

#[test]
fn malformed_rpc_path_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query @rpc(path: "no-leading-slash")
}
"#,
    )?;
    assert!(e.contains("must start with `/`"), "{e}");
    Ok(())
}

/// A service version prefixes every path in it, derived or pinned with `@rpc`.
#[test]
fn service_version_prefixes_every_path() -> TestResult {
    let api = compile(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service @version(n: 2) {
  get(input: I!): User! @query
  pinned(input: I!): User! @query @rpc(path: "/user_pinned")
}
"#,
    )?;

    let paths: Vec<&str> = api.services[0]
        .operations
        .iter()
        .map(|o| o.path.as_str())
        .collect();
    assert_eq!(paths, ["/v2/rpc/users/get", "/v2/user_pinned"]);
    Ok(())
}

/// The point of a per-operation version: one endpoint moves to `v2` while the
/// rest of its service keeps serving `v1`, and both paths coexist.
#[test]
fn operation_version_overrides_the_service_one() -> TestResult {
    let api = compile(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service @version(n: 1) {
  get(input: I!): User! @query @rpc(path: "/user_get")
  get_v2(input: I!): User! @query @rpc(path: "/user_get") @version(n: 2)
}
"#,
    )?;

    let paths: Vec<&str> = api.services[0]
        .operations
        .iter()
        .map(|o| o.path.as_str())
        .collect();
    assert_eq!(paths, ["/v1/user_get", "/v2/user_get"]);
    Ok(())
}

/// An SDL that never mentions a version stays unversioned rather than becoming
/// `v1`, so the directive is what moves a route and nothing moves by default.
#[test]
fn a_path_without_a_version_is_left_alone() -> TestResult {
    let api = compile(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query @rpc(path: "/user_get")
}
"#,
    )?;

    assert_eq!(api.services[0].operations[0].path, "/user_get");
    Ok(())
}

#[test]
fn version_below_one_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query @version(n: 0)
}
"#,
    )?;
    assert!(e.contains("must be 1 or greater"), "{e}");
    Ok(())
}

/// A version has nothing to prefix on an output type, so it must not look like
/// it had an effect there.
#[test]
fn version_on_a_non_service_object_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type User @version(n: 2) { id: UUID! }
"#,
    )?;
    assert!(e.contains("@version applies to a @service"), "{e}");
    Ok(())
}

/// A constraint that cannot hold for the type it is attached to is not a
/// stricter rule but no rule at all, so it must not compile.
#[test]
fn length_on_a_number_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { count: Int! @length(min: 2) }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query
}
"#,
    )?;
    assert!(e.contains("@length applies to a string or a list"), "{e}");
    Ok(())
}

#[test]
fn range_on_a_string_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { name: String! @range(min: 2) }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query
}
"#,
    )?;
    assert!(e.contains("@range applies to a number"), "{e}");
    Ok(())
}

/// `@pattern` on a list would match the array itself, which no target can do.
#[test]
fn pattern_on_a_list_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { names: [String!]! @pattern(value: "^a") }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query
}
"#,
    )?;
    assert!(e.contains("@pattern applies to a string"), "{e}");
    Ok(())
}

/// Counting the elements of a list is what `@length` means there, so this is the
/// one case where a non-string may carry it.
#[test]
fn length_on_a_list_counts_elements() -> TestResult {
    let api = compile(
        r#"
input I { names: [String!]! @length(min: 1, max: 5) }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query
}
"#,
    )?;

    let ApiType::InputObject(input) = api.find_type("I").ok_or("input exists")? else {
        return Err("`I` is an input object".into());
    };
    assert_eq!(input.fields[0].constraints.min_length, Some(1));
    Ok(())
}

/// A tag no union names would silently do nothing, so it is rejected instead.
#[test]
fn variant_tag_outside_a_union_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type Alone @variant(tag: "alone") { id: UUID! }
"#,
    )?;
    assert!(e.contains("no union has it as a member"), "{e}");
    Ok(())
}

/// Two members answering to one tag make the wire ambiguous in both directions.
#[test]
fn duplicate_variant_tags_are_rejected() -> TestResult {
    let e = expect_error(
        r#"
type A @variant(tag: "same") { a: String! }
type B @variant(tag: "same") { b: String! }
union U @discriminator(field: "kind") = A | B
type Wrapper { u: U! }
"#,
    )?;
    assert!(e.contains("share the tag `same`"), "{e}");
    Ok(())
}

#[test]
fn variant_tag_reaches_the_union_member() -> TestResult {
    let api = compile(
        r#"
type A @variant(tag: "a-on-the-wire") { a: String! }
type B { b: String! }
union U @discriminator(field: "kind") = A | B
type Wrapper { u: U! }
"#,
    )?;

    let ApiType::Union(u) = api.find_type("U").ok_or("union exists")? else {
        return Err("`U` is a union".into());
    };
    assert_eq!(u.members[0].tag, "a-on-the-wire");
    // Without `@variant` the tag stays the type name, so nothing changes for a
    // member that never asked for one.
    assert_eq!(u.members[1].tag, "B");
    Ok(())
}

#[test]
fn one_of_with_non_null_member_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input A { a: String! }
input B { b: String! }
input Bad @oneOf { a: A! b: B }
"#,
    )?;
    assert!(e.contains("must be nullable"), "{e}");
    Ok(())
}

#[test]
fn one_of_with_single_variant_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input A { a: String! }
input Bad @oneOf { a: A }
"#,
    )?;
    assert!(e.contains("at least two variants"), "{e}");
    Ok(())
}

#[test]
fn one_of_with_list_member_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input A { a: String! }
input Bad @oneOf { a: A list: [String] }
"#,
    )?;
    assert!(e.contains("must not be a list"), "{e}");
    Ok(())
}

/// A numeric newtype has no runtime `ValidateRange`, so `@range` reaching into
/// it is rejected in the SDL — the failure this project is built to move out
/// of rustc. Both directions of the inheritance are covered: the bound on the
/// scalar, and the bound on the field.
#[test]
fn a_range_on_a_newtype_scalar_without_rust_range_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
scalar Money @scalar(rust: "u32", typescript: "number", openapiType: "integer", rustNewtype: true) @range(min: 1)
input I { m: Money }
"#,
    )?;
    assert!(e.contains("rustRange"), "{e}");
    Ok(())
}

#[test]
fn a_field_range_on_a_newtype_field_without_rust_range_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
scalar Money @scalar(rust: "u32", typescript: "number", openapiType: "integer", rustNewtype: true)
input I { m: Money @range(min: 1) }
"#,
    )?;
    assert!(e.contains("rustRange"), "{e}");
    Ok(())
}

/// The mirror of the previous pair: opting into `@range` without a newtype
/// wraps nothing, so it is rejected where it is declared.
#[test]
fn rust_range_without_rust_newtype_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
scalar Bad @scalar(rust: "u32", typescript: "number", openapiType: "integer", rustRange: true)
input I { m: Bad }
"#,
    )?;
    assert!(e.contains("only applies to a newtype"), "{e}");
    Ok(())
}

#[test]
fn a_newtype_with_rust_range_and_a_bound_compiles() -> TestResult {
    let _ = compile(
        r#"
scalar Good @scalar(rust: "u32", typescript: "number", openapiType: "integer", rustNewtype: true, rustCopy: true, rustRange: true) @range(min: 1)
input I { m: Good }
"#,
    )?;
    Ok(())
}

#[test]
fn union_member_field_named_like_its_discriminator_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type A { kind: String }
type B { kind: String }
union U = A | B
"#,
    )?;
    assert!(e.contains("discriminator"), "{e}");
    Ok(())
}

#[test]
fn custom_discriminator_collision_is_rejected_too() -> TestResult {
    let e = expect_error(
        r#"
type A { provider: String }
type B { provider: String }
union U @discriminator(field: "provider") = A | B
"#,
    )?;
    assert!(e.contains("provider"), "{e}");
    Ok(())
}

#[test]
fn repeated_directive_argument_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { n: Int @length(min: 1) }
type T { x: String }
type S @service {
  op(input: I): T @query @rpc(path: "/a", path: "/b")
}
"#,
    )?;
    assert!(e.contains("argument `path` is repeated"), "{e}");
    Ok(())
}

#[test]
fn union_of_non_objects_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum E { A B }
type T { x: String! }
union U = T | E
"#,
    )?;
    assert!(e.contains("must be an object type"), "{e}");
    Ok(())
}

#[test]
fn union_discriminator_defaults_to_kind() -> TestResult {
    let api = compile(
        r#"
type A { a: String! }
type B { b: String! }
union U = A | B
"#,
    )?;

    let ApiType::Union(u) = api.find_type("U").ok_or("union exists")? else {
        return Err("the type is a union".into());
    };
    assert_eq!(u.tagging, Tagging::Internal { tag: "kind".into() });
    Ok(())
}

/// The pieces a sibling-tagged union needs, with the holder left to each case.
const SIBLING: &str = r#"
enum Kind { flag number }
type Flag @variant(tag: "flag") { tribool: Boolean }
type Num @variant(tag: "number") { min: Int }
union Setting @discriminator(sibling: "kind") = Flag | Num
"#;

/// The content key is the name of the field holding the union, which only the
/// holder knows.
#[test]
fn a_sibling_tag_takes_its_content_key_from_the_holder() -> TestResult {
    let api = compile(&format!(
        "{SIBLING}type Param {{ kind: Kind! settings: Setting! }}"
    ))?;
    let ApiType::Union(u) = api.find_type("Setting").ok_or("union exists")? else {
        return Err("the type is a union".into());
    };
    assert_eq!(
        u.tagging,
        Tagging::Sibling {
            tag: "kind".into(),
            content: "settings".into()
        }
    );
    Ok(())
}

/// The tag names a holder field, so it is spelled as the SDL spells that field
/// and reaches the wire snake_cased like every other field.
#[test]
fn a_camel_case_sibling_tag_names_the_holder_field() -> TestResult {
    let api = compile(
        r#"
enum Kind { a }
type A @variant(tag: "a") { x: Int }
union U @discriminator(sibling: "settingKind") = A
type H { settingKind: Kind! u: U! }
"#,
    )?;
    let ApiType::Union(u) = api.find_type("U").ok_or("union exists")? else {
        return Err("the type is a union".into());
    };
    assert_eq!(
        u.tagging,
        Tagging::Sibling {
            tag: "setting_kind".into(),
            content: "u".into()
        }
    );
    Ok(())
}

/// Beside the member, a member field named like the tag collides with nothing.
#[test]
fn a_sibling_tagged_member_may_declare_a_field_named_like_the_tag() -> TestResult {
    compile(
        r#"
enum Kind { a }
type A @variant(tag: "a") { kind: String! }
union U @discriminator(sibling: "kind") = A
type H { kind: Kind! u: U! }
"#,
    )?;
    Ok(())
}

#[test]
fn field_and_sibling_together_are_rejected() -> TestResult {
    let e = expect_error(
        r#"
type A { a: String! }
union U @discriminator(field: "kind", sibling: "kind") = A
"#,
    )?;
    assert!(e.contains("not both"), "{e}");
    Ok(())
}

#[test]
fn a_sibling_tagged_union_nobody_holds_is_rejected() -> TestResult {
    let e = expect_error(SIBLING)?;
    assert!(e.contains("no object field holds it"), "{e}");
    Ok(())
}

/// One Rust enum spells the content key once, so every holder must agree on it.
#[test]
fn holders_naming_the_field_differently_are_rejected() -> TestResult {
    let e = expect_error(&format!(
        "{SIBLING}type A {{ kind: Kind! settings: Setting! }}\ntype B {{ kind: Kind! config: Setting! }}"
    ))?;
    assert!(e.contains("must share one name"), "{e}");
    Ok(())
}

#[test]
fn a_nullable_or_list_holder_field_is_rejected() -> TestResult {
    for field in ["settings: Setting", "settings: [Setting!]!"] {
        let e = expect_error(&format!("{SIBLING}type Param {{ kind: Kind! {field} }}"))?;
        assert!(e.contains("non-null and not a list"), "{field}: {e}");
    }
    Ok(())
}

#[test]
fn a_holder_without_the_tag_enum_is_rejected() -> TestResult {
    for tag in ["", "kind: String!", "kind: Kind"] {
        let e = expect_error(&format!(
            "{SIBLING}type Param {{ {tag} settings: Setting! }}"
        ))?;
        assert!(
            e.contains("must declare `kind` as a non-null enum"),
            "{tag:?}: {e}"
        );
    }
    Ok(())
}

/// A subset in either direction is a tag the holder cannot read or a member it
/// can never carry.
#[test]
fn a_tag_enum_that_differs_from_the_member_tags_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        "{SIBLING}enum Narrow {{ flag }}\ntype Param {{ kind: Narrow! settings: Setting! }}"
    ))?;
    assert!(e.contains(r#"members with no value: ["number"]"#), "{e}");
    Ok(())
}

#[test]
fn two_sibling_tagged_unions_in_one_holder_are_rejected() -> TestResult {
    let e = expect_error(&format!(
        "{SIBLING}type Param {{ kind: Kind! settings: Setting! other: Setting! }}"
    ))?;
    assert!(e.contains("more than one sibling-tagged union"), "{e}");
    Ok(())
}

#[test]
fn a_sibling_tagged_union_as_an_operation_output_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        "{SIBLING}type Param {{ kind: Kind! settings: Setting! }}\ntype S @service {{ get: Setting! @query }}"
    ))?;
    assert!(e.contains("an operation's output has no holder"), "{e}");
    Ok(())
}

#[test]
fn operation_with_positional_arguments_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type User { id: UUID! }
type Users @service {
  get(id: UUID!, extra: String): User! @query
}
"#,
    )?;
    assert!(e.contains("a single argument named `input`"), "{e}");
    Ok(())
}

/// One argument is allowed, but it has to be the one the wire format expects.
#[test]
fn operation_with_a_misnamed_argument_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(payload: I!): User! @query
}
"#,
    )?;
    assert!(e.contains("a single argument named `input`"), "{e}");
    Ok(())
}

/// An operation reading everything from the session declares no argument, so
/// the SDL no longer needs a placeholder input type with a field nobody reads.
#[test]
fn operation_without_arguments_compiles_with_no_input() -> TestResult {
    let api = compile(
        r#"
type User { id: UUID! }
type Users @service {
  me: User! @query
}
"#,
    )?;

    assert!(
        api.services[0].operations[0].input.is_none(),
        "the absence must reach the IR rather than becoming a synthetic type"
    );
    Ok(())
}

#[test]
fn operation_without_kind_directive_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(input: I!): User!
}
"#,
    )?;
    assert!(
        e.contains("must be annotated with @query, @mutation or @subscription"),
        "{e}"
    );
    Ok(())
}

#[test]
fn operation_input_must_be_input_object() -> TestResult {
    let e = expect_error(
        r#"
type User { id: UUID! }
type Users @service {
  get(input: User!): User! @query
}
"#,
    )?;
    assert!(e.contains("must be an input object"), "{e}");
    Ok(())
}

#[test]
fn input_referencing_output_object_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type User { id: UUID! }
input Bad { user: User }
"#,
    )?;
    assert!(e.contains("references output object"), "{e}");
    Ok(())
}

#[test]
fn output_referencing_input_object_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input In { id: UUID! }
type Bad { field: In }
"#,
    )?;
    assert!(e.contains("references input object"), "{e}");
    Ok(())
}

#[test]
fn unknown_scalar_is_rejected() -> TestResult {
    let e = expect_error("scalar Weird\n")?;
    assert!(e.contains("scalar `Weird` has no target mapping"), "{e}");
    assert!(e.contains("@scalar"), "must name the fix: {e}");
    Ok(())
}

#[test]
fn a_scalar_with_a_mapping_compiles() -> TestResult {
    let api = compile("scalar Money @scalar(rust: \"String\", typescript: \"string\")\n")?;

    let money = api
        .types
        .iter()
        .find_map(|t| match t {
            ApiType::Scalar(s) if s.name == "Money" => Some(s),
            _ => None,
        })
        .ok_or("Money must reach the IR")?;

    assert_eq!(money.rust, "String");
    assert_eq!(money.typescript, "string");
    Ok(())
}

#[test]
fn unknown_directive_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type User @bogus { id: UUID! }
"#,
    )?;
    assert!(e.contains("unknown directive `@bogus`"), "{e}");
    Ok(())
}

#[test]
fn conflicting_query_and_mutation_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query @mutation
}
"#,
    )?;
    assert!(e.contains("both @query and @mutation"), "{e}");
    Ok(())
}

#[test]
fn registry_must_list_the_runtime_codes() -> TestResult {
    let sdl = r#"
scalar UUID
enum ErrorCode { user_not_found }
type UserNotFound @error(code: user_not_found) { id: UUID! }
"#;
    let Err(e) = graphql_rpcgen::compile_str(sdl).map_err(|e| e.to_string()) else {
        return Err("a registry omitting the runtime codes must fail".into());
    };
    assert!(e.contains("must list `invalid_body`"), "{e}");
    Ok(())
}

#[test]
fn errors_are_reported_together() -> TestResult {
    // One run should surface every problem, not stop at the first.
    let e = expect_error(
        r#"
type User { id: UUID! bad: Missing1! }
type Other { x: Missing2! }
"#,
    )?;
    assert!(e.contains("Missing1") && e.contains("Missing2"), "{e}");
    Ok(())
}

#[test]
fn nullability_and_lists_convert_exactly() -> TestResult {
    let api = compile(
        r#"
type Example {
  a: String!
  b: String
  c: [String!]!
  d: [String]
  e: [[Int!]!]!
}
"#,
    )?;

    let ApiType::Object(o) = api.find_type("Example").ok_or("type exists")? else {
        return Err("`Example` is an object".into());
    };
    let field = |name: &str| -> TestResult<&TypeRef> {
        o.fields
            .iter()
            .find(|f| f.name == name)
            .map(|f| &f.ty)
            .ok_or_else(|| format!("`{name}` is a field of `Example`").into())
    };

    assert_eq!(
        field("a")?,
        &TypeRef::Named {
            name: "String".into(),
            nullable: false
        }
    );
    assert_eq!(
        field("b")?,
        &TypeRef::Named {
            name: "String".into(),
            nullable: true
        }
    );
    assert_eq!(
        field("c")?,
        &TypeRef::List {
            inner: Box::new(TypeRef::Named {
                name: "String".into(),
                nullable: false
            }),
            nullable: false,
        }
    );
    assert_eq!(
        field("d")?,
        &TypeRef::List {
            inner: Box::new(TypeRef::Named {
                name: "String".into(),
                nullable: true
            }),
            nullable: true,
        }
    );
    // Nested lists must survive round-tripping through the IR.
    assert_eq!(
        field("e")?,
        &TypeRef::List {
            inner: Box::new(TypeRef::List {
                inner: Box::new(TypeRef::Named {
                    name: "Int".into(),
                    nullable: false
                }),
                nullable: false,
            }),
            nullable: false,
        }
    );
    Ok(())
}

#[test]
fn rpc_path_override_is_honoured() -> TestResult {
    let api = compile(
        r#"
input I { id: UUID! }
type User { id: UUID! }
type Users @service {
  get(input: I!): User! @query @rpc(path: "/internal/users/get")
}
"#,
    )?;

    assert_eq!(api.services[0].operations[0].path, "/internal/users/get");
    Ok(())
}

#[test]
fn services_and_types_are_sorted_for_determinism() -> TestResult {
    let api = compile(
        r#"
input I { id: UUID! }
type Zebra { id: UUID! }
type Apple { id: UUID! }
type Zulu @service { b(input: I!): Zebra! @query a(input: I!): Apple! @query }
type Alpha @service { x(input: I!): Apple! @query }
"#,
    )?;

    let services: Vec<&str> = api.services.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(services, vec!["Alpha", "Zulu"]);

    let zulu_ops: Vec<&str> = api.services[1]
        .operations
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    assert_eq!(zulu_ops, vec!["a", "b"]);

    let mut sorted = api.types.iter().map(|t| t.name()).collect::<Vec<_>>();
    let original = sorted.clone();
    sorted.sort();
    assert_eq!(original, sorted, "types must be emitted in sorted order");
    Ok(())
}

// ---------------------------------------------------------------------------
// Streams and raw bodies
// ---------------------------------------------------------------------------

/// The binary scalar every raw case below carries. Declared per test rather
/// than in the prelude so the cases that must reject one still see it declared.
const BINARY: &str = r#"
scalar Body
  @scalar(
    rust: "Vec<u8>"
    typescript: "Blob"
    openapiType: "string"
    openapiFormat: "binary"
  )
"#;

#[test]
fn subscription_compiles_and_carries_its_kind() -> TestResult {
    let api = compile(
        r#"
input I { workspace_id: UUID! }
type Event { count: Int! }
type Feed @service {
  events(input: I!): Event! @subscription
}
"#,
    )?;

    let op = &api.services[0].operations[0];
    assert_eq!(op.kind, OperationKind::Subscription);
    // Nothing left to put a body in, so the input has to travel in the URL.
    assert!(op.input_in_query());
    Ok(())
}

#[test]
fn two_kind_directives_are_rejected() -> TestResult {
    let e = expect_error(
        r#"
input I { id: UUID! }
type Event { count: Int! }
type Feed @service {
  events(input: I!): Event! @query @subscription
}
"#,
    )?;
    assert!(e.contains("is both @query and @subscription"), "{e}");
    Ok(())
}

#[test]
fn raw_without_a_direction_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        r#"{BINARY}
input I {{ id: UUID! }}
type R {{ ok: Boolean! }}
type Files @service {{
  get(input: I!): R! @query @raw
}}
"#
    ))?;
    assert!(e.contains("must name at least one of"), "{e}");
    Ok(())
}

#[test]
fn raw_on_a_subscription_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        r#"{BINARY}
input I {{ id: UUID! }}
type Event {{ count: Int! }}
type Feed @service {{
  events(input: I!): Event! @subscription @raw(response: ["text/csv"])
}}
"#
    ))?;
    assert!(e.contains("cannot be combined with @subscription"), "{e}");
    Ok(())
}

/// `@raw(response:)` and a binary return type are one statement made twice.
/// Either half alone describes something that cannot be generated.
#[test]
fn raw_response_without_a_binary_return_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        r#"{BINARY}
input I {{ id: UUID! }}
type R {{ ok: Boolean! }}
type Files @service {{
  get(input: I!): R! @query @raw(response: ["text/csv"])
}}
"#
    ))?;
    assert!(
        e.contains("requires the operation to return a binary"),
        "{e}"
    );
    Ok(())
}

#[test]
fn binary_return_without_raw_response_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        r#"{BINARY}
input I {{ id: UUID! }}
type Files @service {{
  get(input: I!): Body! @query
}}
"#
    ))?;
    assert!(e.contains("must declare @raw(response:)"), "{e}");
    Ok(())
}

#[test]
fn raw_request_needs_exactly_one_binary_field() -> TestResult {
    let e = expect_error(&format!(
        r#"{BINARY}
input I {{ id: UUID!, first: Body!, second: Body! }}
type R {{ ok: Boolean! }}
type Files @service {{
  put(input: I!): R! @mutation @raw(request: ["text/csv"])
}}
"#
    ))?;
    assert!(e.contains("requires exactly one binary input field"), "{e}");
    Ok(())
}

#[test]
fn binary_field_without_raw_request_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        r#"{BINARY}
input I {{ id: UUID!, body: Body! }}
type R {{ ok: Boolean! }}
type Files @service {{
  put(input: I!): R! @mutation
}}
"#
    ))?;
    assert!(e.contains("must declare @raw(request:)"), "{e}");
    Ok(())
}

/// Bytes have no JSON encoding, so a binary field cannot sit inside a response
/// object — it has to be the whole body or nothing.
#[test]
fn binary_field_in_an_output_type_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        r#"{BINARY}
input I {{ id: UUID! }}
type R {{ ok: Boolean!, body: Body! }}
type Files @service {{
  get(input: I!): R! @query
}}
"#
    ))?;
    assert!(e.contains("cannot be a field of an output type"), "{e}");
    Ok(())
}

#[test]
fn raw_request_splits_the_body_from_the_query_parameters() -> TestResult {
    let api = compile(&format!(
        r#"{BINARY}
input I {{ workspace_id: UUID!, body: Body! }}
type R {{ ok: Boolean! }}
type Files @service {{
  put(input: I!): R! @mutation @raw(request: ["text/csv"])
}}
"#
    ))?;

    let op = &api.services[0].operations[0];
    assert!(op.input_in_query());
    assert_eq!(api.body_field(op).map(|f| f.name.as_str()), Some("body"));
    let params: Vec<&str> = api
        .query_fields(op)
        .into_iter()
        .map(|f| f.name.as_str())
        .collect();
    assert_eq!(params, vec!["workspace_id"]);
    Ok(())
}

/// A streamed request is a raw request in every respect but one, so it keeps
/// the body field and the query parameters.
#[test]
fn a_streamed_request_compiles() -> TestResult {
    let api = compile(&format!(
        r#"{BINARY}
input I {{ workspace_id: UUID!, body: Body! }}
type R {{ ok: Boolean! }}
type Files @service {{
  put(input: I!): R!
    @mutation
    @raw(request: ["application/octet-stream"], stream: true)
  plain(input: I!): R! @mutation @raw(request: ["text/csv"], stream: false)
}}
"#
    ))?;

    let ops = &api.services[0].operations;
    let put = ops.iter().find(|o| o.name == "put").ok_or("put")?;
    assert!(put.raw_request_stream);
    assert_eq!(api.body_field(put).map(|f| f.name.as_str()), Some("body"));

    let plain = ops.iter().find(|o| o.name == "plain").ok_or("plain")?;
    assert!(!plain.raw_request_stream);
    Ok(())
}

#[test]
fn stream_without_a_request_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        r#"{BINARY}
input I {{ id: UUID! }}
type Files @service {{
  get(input: I!): Body! @query @raw(response: ["text/csv"], stream: true)
}}
"#
    ))?;
    assert!(e.contains("@raw(stream: true) needs `request:`"), "{e}");
    Ok(())
}

#[test]
fn a_non_boolean_stream_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        r#"{BINARY}
input I {{ id: UUID!, body: Body! }}
type R {{ ok: Boolean! }}
type Files @service {{
  put(input: I!): R! @mutation @raw(request: ["text/csv"], stream: "yes")
}}
"#
    ))?;
    assert!(e.contains("@raw(stream:) must be a boolean"), "{e}");
    Ok(())
}

/// A streamed body never lands in the field, so a bound on the field would
/// measure the empty value left there — whether written on the field or
/// inherited from the scalar.
#[test]
fn length_on_a_streamed_body_is_rejected() -> TestResult {
    let on_field = expect_error(&format!(
        r#"{BINARY}
input I {{ id: UUID!, body: Body! @length(max: 10) }}
type R {{ ok: Boolean! }}
type Files @service {{
  put(input: I!): R! @mutation @raw(request: ["text/csv"], stream: true)
}}
"#
    ))?;
    assert!(
        on_field.contains("@length on `body` cannot apply to a streamed body"),
        "{on_field}"
    );

    let on_scalar = expect_error(
        r#"
scalar Body
  @scalar(rust: "Vec<u8>", typescript: "Blob", openapiType: "string", openapiFormat: "binary")
  @length(max: 10)
input I { id: UUID!, body: Body! }
type R { ok: Boolean! }
type Files @service {
  put(input: I!): R! @mutation @raw(request: ["text/csv"], stream: true)
}
"#,
    )?;
    assert!(
        on_scalar.contains("@length on `body` cannot apply to a streamed body"),
        "{on_scalar}"
    );
    Ok(())
}

/// GraphQL enum values must be identifiers and several wire vocabularies are
/// not, so the tag is what a value actually serialises to.
#[test]
fn enum_variant_tag_becomes_the_wire_name() -> TestResult {
    let api = compile(
        r#"
enum Kind {
  document
  content_rule @variant(tag: "content-rule")
}
type Wrapper { kind: Kind! }
"#,
    )?;

    let ApiType::Enum(e) = api.find_type("Kind").ok_or("enum exists")? else {
        return Err("`Kind` is an enum".into());
    };
    // Untagged values keep their SDL spelling, so a value that never asked for
    // a tag is unaffected by one appearing next to it.
    assert_eq!(e.values[0].wire_name(), "document");
    assert_eq!(e.values[1].wire_name(), "content-rule");
    assert_eq!(e.values[1].name, "content_rule");
    Ok(())
}

/// Two values serialising to one string are ambiguous decoding and lossy
/// encoding, which no target can encode its way out of.
#[test]
fn colliding_enum_wire_names_are_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum Kind {
  a @variant(tag: "same")
  b @variant(tag: "same")
}
type Wrapper { kind: Kind! }
"#,
    )?;
    assert!(e.contains("both serialise to `same`"), "{e}");
    Ok(())
}

/// A tag colliding with an untagged value's own name is the same ambiguity,
/// reached from the other side.
#[test]
fn an_enum_tag_may_not_shadow_another_value() -> TestResult {
    let e = expect_error(
        r#"
enum Kind {
  document
  doc @variant(tag: "document")
}
type Wrapper { kind: Kind! }
"#,
    )?;
    assert!(e.contains("both serialise to `document`"), "{e}");
    Ok(())
}

/// Every Rust enum gets `ALL`, `from_name` and `as_str`. A registry code keeps
/// its SDL spelling as its Rust variant, so a code spelt as one of them would
/// shadow the generated item, which rustc only warns about.
#[test]
fn a_registry_code_may_not_shadow_a_generated_enum_item() -> TestResult {
    for name in ["ALL", "from_name", "as_str"] {
        let sdl = format!(
            "scalar UUID\nenum ErrorCode {{ invalid_body internal_error {name} }}\n\
             type T {{ id: UUID! }}\n"
        );
        let Err(e) = graphql_rpcgen::compile_str(&sdl).map_err(|e| e.to_string()) else {
            return Err(format!("a registry listing `{name}` must fail").into());
        };
        assert!(e.contains(&format!("cannot list `{name}`")), "{e}");
    }
    Ok(())
}

/// An ordinary enum's variants are PascalCase, so the same SDL names are safe
/// there: `ALL` becomes `All`.
#[test]
fn an_ordinary_enum_may_name_a_value_all() -> TestResult {
    compile("enum Filter { ALL as_str from_name }\ntype T { f: Filter! }\n")?;
    Ok(())
}

// --- Names that reach a target as an identifier -------------------------------

/// Overriding a built-in is what `scalar` redeclaration is for, and the
/// duplicate check below must not take it away.
#[test]
fn a_scalar_may_still_replace_a_builtin() -> TestResult {
    let api = compile(
        r#"
scalar Int @scalar(rust: "i64", typescript: "number", openapiType: "integer")
type T { n: Int! }
"#,
    )?;
    assert_eq!(api.find_scalar("Int").map(|s| s.rust.as_str()), Some("i64"));
    Ok(())
}

/// The overwrite that replaced a built-in also replaced anything else of the
/// same name, so an object type could be swapped for a scalar with no word
/// said about it.
#[test]
fn a_scalar_may_not_take_the_name_of_an_object_type() -> TestResult {
    let e = expect_error(
        r#"
type Foo { a: String! }
scalar Foo @scalar(rust: "String", typescript: "string", openapiType: "string")
"#,
    )?;
    assert!(e.contains("duplicate type `Foo`"), "{e}");
    Ok(())
}

#[test]
fn a_scalar_declared_twice_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
scalar Foo @scalar(rust: "String", typescript: "string", openapiType: "string")
scalar Foo @scalar(rust: "i64", typescript: "number", openapiType: "integer")
"#,
    )?;
    assert!(e.contains("duplicate type `Foo`"), "{e}");
    Ok(())
}

/// Field names are normalized to snake_case, so two spellings can arrive as one
/// JSON key — and as one Rust field declared twice.
#[test]
fn two_fields_normalising_to_one_wire_name_are_rejected() -> TestResult {
    let e = expect_error("type User { userId: String! user_id: String! }")?;
    assert!(e.contains("both become `user_id`"), "{e}");
    Ok(())
}

#[test]
fn the_same_collision_in_an_input_is_rejected() -> TestResult {
    let e = expect_error("input User { userId: String! user_id: String! }")?;
    assert!(e.contains("both become `user_id`"), "{e}");
    Ok(())
}

/// Most keywords survive as `r#name`; these three do not exist in that form.
#[test]
fn a_field_named_after_an_unescapable_keyword_is_rejected() -> TestResult {
    for name in ["self", "crate", "super"] {
        let e = expect_error(&format!("type T {{ {name}: String! }}"))?;
        assert!(e.contains("no Rust spelling"), "{name}: {e}");
    }
    Ok(())
}

/// The escape does work for the rest, including one reserved after the list
/// was first written.
#[test]
fn a_field_named_after_an_escapable_keyword_compiles() -> TestResult {
    compile("type T { try: String! type: String! match: String! }")?;
    Ok(())
}

/// The trait method, the handler and the client method are all the snake_case
/// of the operation name, and the path check cannot see this: the two spellings
/// below are different routes.
#[test]
fn two_operations_normalising_to_one_method_are_rejected() -> TestResult {
    let e = expect_error(
        r#"
type Users @service {
  getById: String! @query
  get_by_id: String! @query
}
"#,
    )?;
    assert!(e.contains("both become `get_by_id`"), "{e}");
    Ok(())
}

#[test]
fn an_operation_named_after_an_unescapable_keyword_is_rejected() -> TestResult {
    let e = expect_error("type Users @service { self: String! @query }")?;
    assert!(e.contains("no Rust spelling"), "{e}");
    Ok(())
}

/// The id lowercases both halves, so two operations can share one while their
/// paths differ — and a generated OpenAPI client would keep only one of them.
#[test]
fn two_operations_sharing_an_operation_id_are_rejected() -> TestResult {
    let e = expect_error(
        r#"
type Users @service {
  getById: String! @query @rpc(path: "/a")
  getbyid: String! @query @rpc(path: "/b")
}
"#,
    )?;
    assert!(e.contains("duplicate operationId `users_getbyid`"), "{e}");
    Ok(())
}

/// Recasing loses what told two names apart: `Users.getAll` and `UsersGet.all`
/// are two paths and two operationIds, yet one handler, one set of `wire`
/// statics and one codes type. Reported where the later one is declared,
/// naming the earlier one's declaration.
#[test]
fn two_operations_deriving_one_generated_name_are_rejected() -> TestResult {
    let e = expect_error(
        r#"
type Users @service {
  getAll: String! @query
}
type UsersGet @service {
  all: String! @query
}
"#,
    )?;
    assert!(
        e.contains("`UsersGet.all` and `Users.getAll` (declared at <memory>:"),
        "{e}"
    );
    assert!(e.contains("the Rust handler `users_get_all`"), "{e}");
    assert!(e.contains("the `wire` statics `USERS_GET_ALL_*`"), "{e}");
    assert!(e.contains("the codes type `UsersGetAllCodes`"), "{e}");
    assert!(e.contains("  - <memory>:"), "positioned: {e}");
    Ok(())
}

/// A service is a Rust module, a client accessor and a key of TypeScript's
/// `createApi`, all recased: `Users` and `USERS` are one of each.
#[test]
fn two_services_deriving_one_generated_name_are_rejected() -> TestResult {
    let e = expect_error(
        r#"
type Users @service { a: String! @query }
type USERS @service { b: String! @query }
"#,
    )?;
    // Refused where the second is declared, naming the first.
    assert!(
        e.contains(
            "<memory>:15:1: service `USERS` and service `Users` (declared at <memory>:14:1)"
        ),
        "{e}"
    );
    assert!(e.contains("the TypeScript `createApi` key `users`"), "{e}");
    assert!(
        e.contains("the Rust module and client accessor `users`"),
        "{e}"
    );
    Ok(())
}

/// Every operation can answer the runtime's own codes, and the generated server
/// and client are typed over the registry they belong to — an operation without
/// `@throws` needs it as much as one with.
#[test]
fn operations_without_a_registry_are_rejected() -> TestResult {
    let sdl = "type Users @service { get: String! @query }";
    let Err(e) = graphql_rpcgen::compile_str(sdl).map_err(|e| e.to_string()) else {
        return Err("operations without `ErrorCode` must fail".into());
    };
    assert!(
        e.contains("`Users.get`: an API with operations must declare `enum ErrorCode`"),
        "{e}"
    );
    assert!(e.contains("`invalid_body` and `internal_error`"), "{e}");
    Ok(())
}

/// An API of types alone has nothing to fail, and so no registry to declare.
#[test]
fn types_without_operations_need_no_registry() -> TestResult {
    graphql_rpcgen::compile_str("type User { name: String! }")?;
    Ok(())
}

/// The discriminator is the one wire name that arrives as a directive argument
/// rather than as a GraphQL name, and TypeScript spells it as a bare key.
#[test]
fn a_discriminator_that_is_not_an_identifier_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type CardPay { last4: String! }
type CashPay { note: String! }
union Pay @discriminator(field: "kind-of") = CardPay | CashPay
"#,
    )?;
    assert!(e.contains("must be an identifier"), "{e}");
    Ok(())
}

/// The path is spelled into a Rust string literal by the built-in templates,
/// which do not escape it.
#[test]
fn a_path_carrying_a_quote_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type Users @service {
  get: String! @query @rpc(path: "/a\"b")
}
"#,
    )?;
    assert!(e.contains("unreserved URL characters"), "{e}");
    // The older rule still has to be stated, since it is the common mistake.
    assert!(e.contains("must start with `/`"), "{e}");
    Ok(())
}

// --- Bounds that nothing can satisfy ------------------------------------------

#[test]
fn a_length_with_min_above_max_is_rejected() -> TestResult {
    let e = expect_error("input I { name: String! @length(min: 10, max: 5) }")?;
    assert!(e.contains("nothing satisfies it"), "{e}");
    Ok(())
}

#[test]
fn a_range_with_min_above_max_is_rejected() -> TestResult {
    let e = expect_error("input I { n: Int! @range(min: 10, max: 1) }")?;
    assert!(e.contains("nothing satisfies it"), "{e}");
    Ok(())
}

/// A length counts things, and `validator` measures against a `u64`: the
/// generated `length(min = -5)` does not compile.
#[test]
fn a_negative_length_bound_is_rejected() -> TestResult {
    let e = expect_error("input I { name: String! @length(min: -5) }")?;
    assert!(e.contains("must not be negative"), "{e}");
    Ok(())
}

/// Neither declaration is inverted on its own; the pair only exists once the
/// field's rule and the scalar's are resolved together.
#[test]
fn a_field_bound_inverting_its_scalars_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
scalar Nick
  @scalar(rust: "String", typescript: "string", openapiType: "string")
  @length(max: 5)
input I { nick: Nick! @length(min: 10) }
"#,
    )?;
    assert!(e.contains("resolves to an empty range"), "{e}");
    Ok(())
}

// --- Patterns that must run in two languages ----------------------------------

#[test]
fn an_empty_pattern_is_rejected() -> TestResult {
    let e = expect_error(r#"input I { s: String! @pattern(value: "") }"#)?;
    assert!(e.contains("@pattern is empty"), "{e}");
    Ok(())
}

/// The zod target emits the pattern as a `/.../` literal carrying no flags, so
/// an inline flag group is a syntax error in the browser.
#[test]
fn an_inline_flag_group_is_rejected() -> TestResult {
    let e = expect_error(r#"input I { s: String! @pattern(value: "(?i)^a+$") }"#)?;
    assert!(e.contains("the browser cannot read"), "{e}");
    assert!(e.contains("(?i"), "must name the construct: {e}");
    Ok(())
}

#[test]
fn rust_only_regex_constructs_are_rejected() -> TestResult {
    for (pattern, construct) in [
        (r"^\\p{L}+$", r"\p{"),
        (r"^(?P<a>x)$", "(?P<"),
        (r"^[[:alpha:]]+$", "[[:"),
        (r"\\Aabc", r"\A"),
    ] {
        let e = expect_error(&format!(
            r#"input I {{ s: String! @pattern(value: "{pattern}") }}"#
        ))?;
        assert!(e.contains(construct), "{pattern}: {e}");
    }
    Ok(())
}

/// The scan has to tell a group opener from a literal paren, or it would
/// refuse the most ordinary pattern there is.
#[test]
fn a_portable_pattern_with_escaped_parens_compiles() -> TestResult {
    compile(r#"input I { s: String! @pattern(value: "^\\(?[0-9]+\\)?$") }"#)?;
    Ok(())
}

/// The two group forms JavaScript shares with the Rust crate stay allowed.
#[test]
fn portable_group_forms_compile() -> TestResult {
    compile(r#"input I { s: String! @pattern(value: "^(?:ab)+(?<tail>c)$") }"#)?;
    Ok(())
}

// --- @http ---------------------------------------------------------------------

/// Each `@http` mistake, by what the message must say about it.
#[test]
fn malformed_http_bindings_are_rejected() -> TestResult {
    let types = r#"
input I { id: String! name: String note: String }
input N { id: String }
type R { id: String! }
"#;
    let cases: &[(&str, &str)] = &[
        (r#"@http(path: "/r")"#, "needs `method:`"),
        (r#"@http(method: FETCH, path: "/r")"#, "must be one of GET"),
        (r#"@http(method: GET)"#, "needs `path:`"),
        (r#"@http(method: GET, path: "r")"#, "must start with `/`"),
        (
            r#"@http(method: GET, path: "/r/{Id}")"#,
            "must start with `/`",
        ),
        (
            r#"@http(method: GET, path: "/r/x{id}")"#,
            "must start with `/`",
        ),
        (
            r#"@http(method: GET, path: "/r/{id}/{id}")"#,
            "names `{id}` twice",
        ),
        (
            r#"@http(method: GET, path: "/r", body: FORM)"#,
            "carries no body",
        ),
        (
            r#"@http(method: DELETE, path: "/r", body: JSON)"#,
            "carries no body",
        ),
        (
            r#"@http(method: POST, path: "/r", body: NONE)"#,
            "carries its input in the body",
        ),
        (
            r#"@http(method: ANY, path: "/r", body: JSON)"#,
            "JSON cannot be one of them",
        ),
        (
            r#"@http(method: GET, path: "/r", body: XML)"#,
            "must be NONE, JSON or FORM",
        ),
        (
            r#"@http(method: GET, path: "/r", envelope: "no")"#,
            "must be a boolean",
        ),
        (
            r#"@http(method: GET, path: "/r") @rpc(path: "/r2")"#,
            "both name the route",
        ),
        (
            r#"@http(method: GET, path: "/r/{missing}")"#,
            "is not a field of the input",
        ),
        (
            r#"@http(method: GET, path: "/r/{name}")"#,
            "must be a required scalar or enum",
        ),
        (r#"@http(method: GET, path: "/r", verb: GET)"#, "verb"),
    ];
    for (directive, expected) in cases {
        let body =
            format!("{types}type S @service {{\n  op(input: I!): R! @query {directive}\n}}\n");
        let e = expect_error(&body)?;
        assert!(
            e.contains(expected),
            "{directive}: expected `{expected}` in: {e}"
        );
    }
    Ok(())
}

#[test]
fn http_does_not_combine_with_subscription_raw_or_mcp() -> TestResult {
    let e = expect_error(
        r#"
input I { id: String! }
type R { id: String! }
type S @service {
  op(input: I!): R! @subscription @http(method: GET, path: "/r")
}
"#,
    )?;
    assert!(e.contains("cannot be combined with @subscription"), "{e}");

    let e = expect_error(
        r#"
scalar Binary @scalar(rust: "Vec<u8>", typescript: "Blob", openapiType: "string", openapiFormat: "binary")
input I { id: String! }
type S @service {
  op(input: I!): Binary! @query @raw(response: ["text/csv"]) @http(method: GET, path: "/r")
}
"#,
    )?;
    assert!(e.contains("cannot be combined with @raw"), "{e}");

    let e = expect_error(
        r#"
input I { id: String! }
type R { id: String! }
type S @service @mcp {
  op(input: I!): R! @query @http(method: GET, path: "/r")
}
"#,
    )?;
    assert!(e.contains("cannot be an MCP tool"), "{e}");
    Ok(())
}

/// Bytes on an `@http` operation are refused once, without the advice to add
/// `@raw`, which `@http` refuses in turn.
#[test]
fn http_binary_fields_are_refused_without_raw_advice() -> TestResult {
    let e = expect_error(
        r#"
scalar Binary @scalar(rust: "Vec<u8>", typescript: "Blob", openapiType: "string", openapiFormat: "binary")
input I { file: Binary! }
type R { id: String! }
type S @service {
  up(input: I!): R! @mutation @http(method: POST, path: "/u")
}
"#,
    )?;
    assert!(e.contains("which only a @raw operation carries"), "{e}");
    assert!(!e.contains("must declare @raw"), "{e}");

    let e = expect_error(
        r#"
scalar Binary @scalar(rust: "Vec<u8>", typescript: "Blob", openapiType: "string", openapiFormat: "binary")
input I { id: String! }
type S @service {
  down(input: I!): Binary! @query @http(method: GET, path: "/d")
}
"#,
    )?;
    assert!(e.contains("@http does not combine with @raw"), "{e}");
    assert!(!e.contains("must declare @raw"), "{e}");
    Ok(())
}

/// A route no client reaches as mounted is refused: URL parsing drops `.` and
/// `..`, and `//` is no route a caller writes. A trailing slash is a route.
/// A quoted method or an unquoted path is named as what it is, not as absent.
#[test]
fn http_paths_and_arguments_are_spelled_as_written() -> TestResult {
    for path in ["/a/../b", "/a/./b", "/a//b", "/.."] {
        let e = expect_error(&format!(
            r#"
input I {{ id: String! }}
type R {{ id: String! }}
type S @service {{
  get(input: I!): R! @query @http(method: GET, path: "{path}")
}}
"#
        ))?;
        assert!(e.contains("must start with `/`"), "{path}: {e}");
    }
    compile(
        r#"
input I { id: String! }
type R { id: String! }
type S @service {
  get(input: I!): R! @query @http(method: GET, path: "/a/")
  root(input: I!): R! @query @http(method: GET, path: "/")
}
"#,
    )?;

    let e = expect_error(
        r#"
input I { id: String! }
type R { id: String! }
type S @service {
  get(input: I!): R! @query @http(method: "GET", path: "/a")
}
"#,
    )?;
    assert!(e.contains("written unquoted"), "{e}");
    let e = expect_error(
        r#"
input I { id: String! }
type R { id: String! }
type S @service {
  get(input: I!): R! @query @http(method: GET, path: a)
}
"#,
    )?;
    assert!(e.contains("must be a string"), "{e}");
    Ok(())
}

/// A value read as JSON text has no segment spelling a client writes.
#[test]
fn http_path_parameters_have_a_text_form() -> TestResult {
    let e = expect_error(
        r#"
input I { key: JSON! }
type R { id: String! }
type S @service {
  get(input: I!): R! @query @http(method: GET, path: "/x/{key}")
}
"#,
    )?;
    assert!(e.contains("with a text form"), "{e}");
    Ok(())
}

/// A path parameter is the field's wire name, which is lower snake_case.
#[test]
fn http_path_parameters_are_wire_names() -> TestResult {
    let e = expect_error(
        r#"
input I { userId: String! }
type R { id: String! }
type S @service {
  get(input: I!): R! @query @http(method: GET, path: "/u/{userId}")
}
"#,
    )?;
    assert!(e.contains("lower snake_case"), "{e}");
    Ok(())
}

#[test]
fn http_path_parameters_need_an_input() -> TestResult {
    let e = expect_error(
        r#"
type R { id: String! }
type S @service {
  op: R! @query @http(method: GET, path: "/r/{id}")
}
"#,
    )?;
    assert!(e.contains("takes no input"), "{e}");
    Ok(())
}

/// A path is shared by operations of different methods; `ANY` shares it with
/// nothing, and two of one method are the duplicate they always were.
#[test]
fn http_paths_are_unique_per_method() -> TestResult {
    let api = compile(
        r#"
input I { id: String! }
type R { id: String! }
type S @service {
  get(input: I!): R! @query @http(method: GET, path: "/r/{id}")
  drop(input: I!): R! @mutation @http(method: DELETE, path: "/r/{id}")
}
"#,
    )?;
    let ops = &api.services.first().ok_or("one service")?.operations;
    assert_eq!(ops.len(), 2);

    for second in [
        r#"@http(method: GET, path: "/r/{id}")"#,
        r#"@http(method: ANY, path: "/r/{id}")"#,
    ] {
        let e = expect_error(&format!(
            r#"
input I {{ id: String! }}
type R {{ id: String! }}
type S @service {{
  get(input: I!): R! @query @http(method: GET, path: "/r/{{id}}")
  other(input: I!): R! @query {second}
}}
"#
        ))?;
        assert!(e.contains("duplicate RPC path"), "{second}: {e}");
    }
    Ok(())
}

/// `@http` names the URL clients already call: a service's `@version` passes
/// it by, and one of its own is refused rather than moving it.
#[test]
fn http_paths_take_no_version_prefix() -> TestResult {
    let api = compile(
        r#"
input I { id: String! }
type R { id: String! }
type S @service @version(n: 2) {
  get(input: I!): R! @query @http(method: GET, path: "/api/r/{id}")
  rpc(input: I!): R! @query
}
"#,
    )?;
    let ops = &api.services.first().ok_or("one service")?.operations;
    let path = |name: &str| {
        ops.iter()
            .find(|op| op.name == name)
            .map(|op| op.path.as_str())
    };
    assert_eq!(path("get"), Some("/api/r/{id}"));
    assert_eq!(path("rpc"), Some("/v2/rpc/s/rpc"));

    let e = expect_error(
        r#"
input I { id: String! }
type R { id: String! }
type S @service {
  get(input: I!): R! @query @http(method: GET, path: "/api/r/{id}") @version(n: 2)
}
"#,
    )?;
    assert!(e.contains("write the version into @http(path:)"), "{e}");
    Ok(())
}

/// The router keeps one name per parameter position, whatever the method and
/// whatever follows: two names there are a startup panic, so they are an
/// error here. A static segment beside a parameter is not.
#[test]
fn http_path_parameters_keep_one_name_per_position() -> TestResult {
    for (first, second) in [
        ("/r/{id}", "/r/{item_id}"),
        ("/r/{id}/a", "/r/{item_id}/b"),
        ("/r/{id}", "/r/{item_id}/b"),
    ] {
        let e = expect_error(&format!(
            r#"
input I {{ id: String! item_id: String! }}
type R {{ id: String! }}
type S @service {{
  get(input: I!): R! @query @http(method: GET, path: "{first}")
  drop(input: I!): R! @mutation @http(method: DELETE, path: "{second}")
}}
"#
        ))?;
        assert!(
            e.contains("one route cannot name it twice"),
            "{first} / {second}: {e}"
        );
    }

    compile(
        r#"
input I { id: String! }
type R { id: String! }
type S @service {
  get(input: I!): R! @query @http(method: GET, path: "/r/{id}")
  sub(input: I!): R! @query @http(method: GET, path: "/r/{id}/sub")
  fixed: R! @query @http(method: GET, path: "/r/new")
}
"#,
    )?;
    Ok(())
}

/// What a well-formed binding compiles to, defaults included.
#[test]
fn http_binding_reaches_the_ir() -> TestResult {
    use graphql_rpcgen::ir::{HttpBody, HttpMethod};
    let api = compile(
        r#"
input I { user_id: String! note: String }
type R { id: String! }
type S @service {
  get(input: I!): R! @query @http(method: GET, path: "/api/user/{user_id}", envelope: false)
  put(input: I!): R! @mutation @http(method: PUT, path: "/api/user/{user_id}")
  any(input: I!): R! @query @http(method: ANY, path: "/api/any", body: FORM)
}
"#,
    )?;
    let ops = &api.services.first().ok_or("one service")?.operations;
    let find = |name: &str| {
        ops.iter()
            .find(|op| op.name == name)
            .and_then(|op| op.http.clone())
    };

    let get = find("get").ok_or("get is @http")?;
    assert_eq!(
        (get.method, get.body, get.envelope),
        (HttpMethod::Get, HttpBody::None, false)
    );
    assert_eq!(get.path_params, vec!["user_id".to_string()]);

    let put = find("put").ok_or("put is @http")?;
    assert_eq!(
        (put.method, put.body, put.envelope),
        (HttpMethod::Put, HttpBody::Json, true)
    );

    let any = find("any").ok_or("any is @http")?;
    assert_eq!((any.method, any.body), (HttpMethod::Any, HttpBody::Form));
    let any_op = ops.iter().find(|op| op.name == "any").ok_or("any")?;
    assert_eq!(
        (any_op.http_method(), any_op.client_method()),
        ("ANY", "POST")
    );
    Ok(())
}

#[test]
fn explicit_nulls_is_for_output_types() -> TestResult {
    let e = expect_error(
        r#"
type R { id: String! }
type S @service @explicitNulls { op: R! @query }
"#,
    )?;
    assert!(e.contains("a @service has no fields to write"), "{e}");
    let e = expect_error(
        r#"
input I @explicitNulls { id: String }
type R { id: String! }
type S @service { op(input: I!): R! @query }
"#,
    )?;
    assert!(e.contains("explicitNulls"), "{e}");
    Ok(())
}

/// A type spelt like an item the generated Rust declares itself, or like a
/// prelude name it writes unqualified, is refused: the generated module would
/// declare it twice, or read the SDL's type where it means its own. Each is
/// refused with what it collides with.
#[test]
fn a_type_spelt_like_a_generated_item_is_rejected() -> TestResult {
    for (name, what) in [
        ("Rt", "the server's runtime alias"),
        ("Failure", "the types module's `Failure` alias"),
        ("FromRequestContext", "the server's context trait"),
        ("ApiClient", "the Rust client"),
        ("UsersService", "the trait of service `Users`"),
        (
            "UsersOperations",
            "the Rust client's group for service `Users`",
        ),
        ("UsersGetCodes", "the codes type of `Users.get`"),
        ("Result", "Rust's prelude `Result`"),
        ("Vec", "Rust's prelude `Vec`"),
        ("From", "Rust's prelude `From`"),
    ] {
        let e = expect_error(&format!(
            r#"
input I {{ id: UUID! }}
type {name} {{ id: UUID! }}
type Users @service {{
  get(input: I!): {name}! @query
}}
"#
        ))?;
        assert!(
            e.contains(&format!("type `{name}` is spelt like {what}")),
            "{name}: {e}"
        );
    }
    Ok(())
}

/// A newtype scalar is a Rust item and is held to the same names; a scalar
/// mapped to a Rust type declares none, and is not.
#[test]
fn only_a_newtype_scalar_is_held_to_the_generated_names() -> TestResult {
    let e = expect_error(
        r#"
scalar Box @scalar(rust: "String", typescript: "string", openapiType: "string", rustNewtype: true)
type T { b: Box! }
"#,
    )?;
    assert!(
        e.contains("type `Box` is spelt like Rust's prelude `Box`"),
        "{e}"
    );

    compile(
        r#"
scalar Rt @scalar(rust: "String", typescript: "string", openapiType: "string")
type T { r: Rt! }
"#,
    )?;
    Ok(())
}

/// Runtime items are not reserved: the generated code names them by path, so
/// a type spelt like one compiles (`fixture_builds` builds such an API).
#[test]
fn a_type_spelt_like_a_runtime_item_compiles() -> TestResult {
    compile(
        r#"
input Request { id: UUID! }
type Response { id: UUID! }
type Refusal { id: UUID! }
type Users @service {
  get(input: Request!): Response! @query
}
"#,
    )?;
    Ok(())
}

/// The checks that run over the IR, which keeps no positions, still report
/// where the SDL declares what they refuse: the operation, for an `@http`
/// binding, a missing `@throws` code or a path used twice — the second of the
/// two — and the registry enum for a runtime code it does not list.
#[test]
fn checks_over_the_ir_are_positioned() -> TestResult {
    let e = expect_error(
        r#"
enum Role @roles { reader }
input I { id: UUID! }
type O { id: UUID! }
type Users @service {
  first(input: I!): O! @query @rpc(path: "/same")
  second(input: I!): O! @query @rpc(path: "/same")
  guarded(input: I!): O! @query @rpc(path: "/guarded") @auth(require: session, role: reader)
  bound(input: I!): O! @query @http(method: GET, path: "/bound/{nope}")
}
"#,
    )?;
    for expected in [
        "<memory>:19:3: `Users.second`: duplicate RPC path `/same`",
        "<memory>:20:3: `Users.guarded`: @auth(role:) is checked before the handler, so \
         @throws must list `role_required` in `codes:` or name a group holding it in \
         `groups:`",
        "<memory>:21:3: `Users.bound`: @http(path:) names `{nope}`, which is not a field of the input",
    ] {
        assert!(e.contains(expected), "`{expected}` in {e}");
    }
    // Without the prelude, whose registry lists every runtime code.
    let e = match graphql_rpcgen::compile_str(
        "enum ErrorCode { invalid_body }\ntype S @service { a: String! @query }",
    ) {
        Ok(_) => return Err("a registry missing a runtime code must be refused".into()),
        Err(e) => e.to_string(),
    };
    assert!(
        e.contains("<memory>:1:1: `ErrorCode` must list `internal_error`"),
        "{e}"
    );
    Ok(())
}

/// Two groups, one including the other, and operations naming them; the line
/// numbers below count from the prelude's end.
const GROUPS: &str = r#"
enum AccessCode @errorGroup { forbidden storage_unavailable }
"""Folders."""
enum FolderCode @errorGroup(includes: [AccessCode]) {
  kind_conflict @message(text: "a file holds the name")
  name_refused
}
input I { id: UUID! }
type O { id: UUID! }
"#;

/// A group's values are its own codes, then its includes', then the
/// registry's `internal_error`; the registry lists every group's own codes;
/// an operation's codes take in a named group's.
#[test]
fn error_groups_flatten_into_the_registry_and_the_operations() -> TestResult {
    let api = compile(&format!(
        "{GROUPS}
type Folders @service {{
  mkdir(input: I!): O! @mutation @throws(codes: [\"x\"], groups: [FolderCode])
}}
"
    ))?;
    let values = |name: &str| -> TestResult<Vec<String>> {
        let ApiType::Enum(e) = api.find_type(name).ok_or("enum exists")? else {
            return Err(format!("`{name}` is an enum").into());
        };
        Ok(e.values.iter().map(|v| v.name.clone()).collect())
    };
    assert_eq!(
        values("FolderCode")?,
        [
            "kind_conflict",
            "name_refused",
            "forbidden",
            "storage_unavailable",
            "internal_error"
        ]
    );
    assert_eq!(
        values("AccessCode")?,
        ["forbidden", "storage_unavailable", "internal_error"]
    );
    assert_eq!(
        values("ErrorCode")?,
        [
            "invalid_body",
            "internal_error",
            "same",
            "x",
            "not_listed",
            "forbidden",
            "storage_unavailable",
            "kind_conflict",
            "name_refused"
        ]
    );
    let ApiType::Enum(folder) = api.find_type("FolderCode").ok_or("enum exists")? else {
        return Err("`FolderCode` is an enum".into());
    };
    let group = folder
        .error_group
        .as_ref()
        .ok_or("`FolderCode` is a group")?;
    assert_eq!(group.includes, ["AccessCode"]);
    assert_eq!(folder.failure_name().as_deref(), Some("FolderFailure"));
    let message = folder.values.first().and_then(|v| v.message.as_deref());
    assert_eq!(message, Some("a file holds the name"));

    let op = api
        .services
        .first()
        .and_then(|s| s.operations.first())
        .ok_or("one operation")?;
    assert_eq!(
        op.errors,
        [
            "x",
            "kind_conflict",
            "name_refused",
            "forbidden",
            "storage_unavailable"
        ]
    );
    assert_eq!(op.error_groups, ["FolderCode"]);
    Ok(())
}

/// Groups including each other transitively flatten each code once: a
/// diamond's shared group is met through both sides.
#[test]
fn a_diamond_of_includes_holds_each_code_once() -> TestResult {
    let api = compile(
        r#"
enum BaseCode @errorGroup { gone }
enum LeftCode @errorGroup(includes: [BaseCode]) { left }
enum RightCode @errorGroup(includes: [BaseCode]) { right }
enum TopCode @errorGroup(includes: [LeftCode, RightCode]) { top }
"#,
    )?;
    let ApiType::Enum(top) = api.find_type("TopCode").ok_or("enum exists")? else {
        return Err("`TopCode` is an enum".into());
    };
    let names: Vec<&str> = top.values.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["top", "left", "gone", "right", "internal_error"]);
    let group = top.error_group.as_ref().ok_or("a group")?;
    assert_eq!(group.includes, ["LeftCode", "BaseCode", "RightCode"]);
    Ok(())
}

#[test]
fn a_code_in_the_registry_and_a_group_is_rejected() -> TestResult {
    let e = expect_error("enum LockCode @errorGroup { locked same }")?;
    assert!(
        e.contains(
            "<memory>:13:36: error code `same` is declared by `LockCode` and by `ErrorCode` \
             (at <memory>:9:3); a code lives in `ErrorCode` or in exactly one @errorGroup, \
             and a group sharing a code of `ErrorCode` names it in @errorGroup(codes:)"
        ),
        "{e}"
    );
    Ok(())
}

#[test]
fn a_code_in_two_groups_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum LockCode @errorGroup { locked }
enum LeaseCode @errorGroup { locked }
"#,
    )?;
    assert!(
        e.contains("error code `locked` is declared by `LeaseCode` and by `LockCode`"),
        "{e}"
    );
    Ok(())
}

#[test]
fn a_group_cannot_declare_a_runtime_code() -> TestResult {
    let e = expect_error("enum LockCode @errorGroup { locked internal_error }")?;
    assert!(
        e.contains("@errorGroup `LockCode` cannot declare `internal_error`"),
        "{e}"
    );
    assert!(!e.contains("is declared by"), "reported once: {e}");
    Ok(())
}

#[test]
fn including_an_enum_that_is_not_a_group_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum Plain { a }
enum LockCode @errorGroup(includes: [Plain, Missing]) { locked }
"#,
    )?;
    assert!(
        e.contains(
            "<memory>:15:1: enum `LockCode`: @errorGroup(includes:) names `Plain`, which is \
             not an @errorGroup enum"
        ),
        "{e}"
    );
    assert!(
        e.contains("@errorGroup(includes:) names `Missing`, which is not declared"),
        "{e}"
    );
    Ok(())
}

#[test]
fn includes_written_as_strings_are_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum AccessCode @errorGroup { forbidden }
enum LockCode @errorGroup(includes: ["AccessCode"]) { locked }
"#,
    )?;
    assert!(
        e.contains("@errorGroup(includes:) must be a list of group names written bare"),
        "{e}"
    );
    Ok(())
}

/// A cycle is reported once, naming the way round.
#[test]
fn an_include_cycle_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum ACode @errorGroup(includes: [CCode]) { a }
enum BCode @errorGroup(includes: [ACode]) { b }
enum CCode @errorGroup(includes: [BCode]) { c }
"#,
    )?;
    assert!(
        e.contains("@errorGroup `ACode` includes itself: ACode -> CCode -> BCode -> ACode"),
        "{e}"
    );
    assert_eq!(e.matches("includes itself").count(), 1, "{e}");
    Ok(())
}

#[test]
fn a_group_including_itself_is_rejected() -> TestResult {
    let e = expect_error("enum LockCode @errorGroup(includes: [LockCode]) { locked }")?;
    assert!(
        e.contains("@errorGroup `LockCode` includes itself: LockCode -> LockCode"),
        "{e}"
    );
    Ok(())
}

/// A group is a type like any other: its name is taken once.
#[test]
fn a_group_spelt_like_another_type_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
type LockCode { id: UUID! }
enum LockCode @errorGroup { locked }
"#,
    )?;
    assert!(e.contains("duplicate type `LockCode`"), "{e}");
    Ok(())
}

/// The group's failure type is an item of the generated Rust too.
#[test]
fn a_type_spelt_like_a_groups_failure_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum LockCode @errorGroup { locked }
type LockFailure { id: UUID! }
"#,
    )?;
    assert!(
        e.contains("type `LockFailure` is spelt like the failure type of error group `LockCode`"),
        "{e}"
    );
    Ok(())
}

#[test]
fn a_group_without_the_code_suffix_is_rejected() -> TestResult {
    for name in ["Locks", "Code"] {
        let e = expect_error(&format!("enum {name} @errorGroup {{ locked }}"))?;
        assert!(
            e.contains(&format!(
                "@errorGroup enum `{name}` must be named `<Area>Code`"
            )),
            "{e}"
        );
    }
    Ok(())
}

#[test]
fn the_registry_cannot_be_a_group() -> TestResult {
    let e = match graphql_rpcgen::compile_str(
        "enum ErrorCode @errorGroup { invalid_body internal_error }",
    ) {
        Ok(_) => return Err("the registry marked as a group must be refused".into()),
        Err(e) => e.to_string(),
    };
    assert!(
        e.contains("`ErrorCode` is the error code registry, which every group's codes join"),
        "{e}"
    );
    Ok(())
}

#[test]
fn a_group_needs_the_registry() -> TestResult {
    let e = match graphql_rpcgen::compile_str("enum LockCode @errorGroup { locked }") {
        Ok(_) => return Err("a group without a registry must be refused".into()),
        Err(e) => e.to_string(),
    };
    assert!(
        e.contains("@errorGroup `LockCode`: a group's codes join the error code registry"),
        "{e}"
    );
    Ok(())
}

#[test]
fn a_group_marked_as_an_access_set_is_rejected() -> TestResult {
    let e = expect_error("enum LockCode @errorGroup @scopes { locked }")?;
    assert!(
        e.contains("enum `LockCode`: an @errorGroup is a set of error codes, apart from @scopes"),
        "{e}"
    );
    Ok(())
}

#[test]
fn throws_naming_a_group_that_is_not_one_is_rejected() -> TestResult {
    let e = expect_error(&format!(
        "{GROUPS}
enum Plain {{ a }}
type Folders @service {{
  mkdir(input: I!): O! @mutation @throws(groups: [Plain, FolderCode, FolderCode])
}}
"
    ))?;
    assert!(
        e.contains(
            "`Folders.mkdir`: @throws(groups:) names `Plain`, which is not an @errorGroup enum"
        ),
        "{e}"
    );
    assert!(
        e.contains("`Folders.mkdir`: @throws(groups:) names `FolderCode` twice"),
        "{e}"
    );
    Ok(())
}

#[test]
fn throws_groups_written_as_strings_are_rejected() -> TestResult {
    let e = expect_error(&format!(
        "{GROUPS}
type Folders @service {{
  mkdir(input: I!): O! @mutation @throws(groups: [\"FolderCode\"])
}}
"
    ))?;
    assert!(
        e.contains("@throws(groups:) must be a list of @errorGroup names written bare"),
        "{e}"
    );
    Ok(())
}

/// `groups:` alone is a whole `@throws`; `codes:` alone stays one too.
#[test]
fn throws_takes_groups_without_codes() -> TestResult {
    let api = compile(&format!(
        "{GROUPS}
type Folders @service {{
  mkdir(input: I!): O! @mutation @throws(groups: [AccessCode])
  stat(input: I!): O! @query @throws(codes: [\"x\"])
}}
"
    ))?;
    let ops = &api.services.first().ok_or("one service")?.operations;
    let errors: Vec<&Vec<String>> = ops.iter().map(|op| &op.errors).collect();
    assert_eq!(
        errors,
        [
            &vec!["forbidden".to_string(), "storage_unavailable".to_string()],
            &vec!["x".to_string()]
        ]
    );
    Ok(())
}

#[test]
fn a_message_on_an_enum_that_holds_no_codes_is_rejected() -> TestResult {
    let e = expect_error(r#"enum Plain { a @message(text: "hello") }"#)?;
    assert!(
        e.contains(
            "<memory>:13:16: enum `Plain`: @message applies to an error code — a value of \
             `ErrorCode` or of an @errorGroup enum — not to `a`"
        ),
        "{e}"
    );
    Ok(())
}

#[test]
fn a_message_that_is_not_a_string_is_rejected() -> TestResult {
    for message in ["@message(text: 3)", "@message(text: hello)", "@message"] {
        let e = expect_error(&format!("enum LockCode @errorGroup {{ locked {message} }}"))?;
        assert!(
            e.contains(
                "enum `LockCode`: value `locked` has a malformed @message, expected a string \
                 `text` argument"
            ),
            "{message}: {e}"
        );
    }
    Ok(())
}

/// The registry's own codes take a message too.
#[test]
fn a_message_on_a_registry_code_is_read() -> TestResult {
    let api = graphql_rpcgen::compile_str(
        r#"enum ErrorCode { invalid_body internal_error gone @message(text: "it is gone") }"#,
    )?;
    let ApiType::Enum(registry) = api.find_type("ErrorCode").ok_or("enum exists")? else {
        return Err("`ErrorCode` is an enum".into());
    };
    let gone = registry.values.iter().find(|v| v.name == "gone");
    assert_eq!(gone.and_then(|v| v.message.as_deref()), Some("it is gone"));
    Ok(())
}

/// A group's tagged code cannot be spelt on the wire like another code, and
/// is reported where the group's code is declared.
#[test]
fn a_group_code_tagged_like_another_code_is_rejected() -> TestResult {
    let e = expect_error(r#"enum LockCode @errorGroup { locked @variant(tag: "same") }"#)?;
    assert!(
        e.contains(
            "<memory>:13:29: enum `LockCode`: code `locked` serialises to `same`, as `same` of \
             `ErrorCode` does"
        ),
        "{e}"
    );
    Ok(())
}

/// Two groups' codes clash the same way, reported at the later group's code.
#[test]
fn group_codes_tagged_alike_in_two_groups_are_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum LeaseCode @errorGroup { leased @variant(tag: "held") }
enum LockCode @errorGroup {
  locked @variant(tag: "held")
}
"#,
    )?;
    assert!(
        e.contains(
            "<memory>:16:3: enum `LockCode`: code `locked` serialises to `held`, as `leased` of \
             `LeaseCode` does"
        ),
        "{e}"
    );
    Ok(())
}

#[test]
fn including_a_group_twice_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum LockCode @errorGroup { locked }
enum FolderCode @errorGroup(includes: [LockCode, LockCode]) { kind_conflict }
"#,
    )?;
    assert!(
        e.contains(
            "<memory>:15:1: enum `FolderCode`: @errorGroup(includes:) names `LockCode` twice"
        ),
        "{e}"
    );
    Ok(())
}

/// A registry code a group names in `codes:` is a value of the group, carried
/// through `includes:` like the group's own codes and into the codes of an
/// operation naming the group; the registry still lists it once.
#[test]
fn a_group_holds_the_registry_codes_it_names() -> TestResult {
    let api = compile(
        r#"
enum AccessCode @errorGroup(codes: ["same"]) { forbidden }
enum FolderCode @errorGroup(includes: [AccessCode], codes: ["invalid_body", "x"]) {
  kind_conflict
}
input I { id: UUID! }
type O { id: UUID! }
type Folders @service {
  mkdir(input: I!): O! @mutation @throws(groups: [FolderCode])
}
"#,
    )?;
    let values = |name: &str| -> TestResult<Vec<String>> {
        let ApiType::Enum(e) = api.find_type(name).ok_or("enum exists")? else {
            return Err(format!("`{name}` is an enum").into());
        };
        Ok(e.values.iter().map(|v| v.name.clone()).collect())
    };
    assert_eq!(
        values("AccessCode")?,
        ["forbidden", "same", "internal_error"]
    );
    assert_eq!(
        values("FolderCode")?,
        [
            "kind_conflict",
            "invalid_body",
            "x",
            "forbidden",
            "same",
            "internal_error"
        ]
    );
    assert_eq!(
        values("ErrorCode")?,
        [
            "invalid_body",
            "internal_error",
            "same",
            "x",
            "not_listed",
            "forbidden",
            "kind_conflict"
        ]
    );
    let op = api
        .services
        .first()
        .and_then(|s| s.operations.first())
        .ok_or("one operation")?;
    assert_eq!(
        op.errors,
        ["kind_conflict", "invalid_body", "x", "forbidden", "same"]
    );
    Ok(())
}

/// A named code keeps the registry's `@message`: it is the registry's value.
#[test]
fn a_named_code_keeps_the_registrys_message() -> TestResult {
    let api = graphql_rpcgen::compile_str(
        r#"
enum ErrorCode {
  invalid_body
  internal_error
  conflict @message(text: "changed meanwhile")
}
enum FolderCode @errorGroup(codes: ["conflict"]) { kind_conflict }
"#,
    )?;
    let ApiType::Enum(folder) = api.find_type("FolderCode").ok_or("enum exists")? else {
        return Err("`FolderCode` is an enum".into());
    };
    let conflict = folder
        .values
        .iter()
        .find(|v| v.name == "conflict")
        .ok_or("`conflict` is a value of the group")?;
    assert_eq!(conflict.message.as_deref(), Some("changed meanwhile"));
    Ok(())
}

#[test]
fn naming_a_code_outside_the_registry_is_rejected() -> TestResult {
    let e = expect_error(r#"enum LockCode @errorGroup(codes: ["never_registered"]) { locked }"#)?;
    assert!(
        e.contains(
            "<memory>:13:1: enum `LockCode`: @errorGroup(codes:) names `never_registered`, \
             which is not a code of `ErrorCode`"
        ),
        "{e}"
    );
    Ok(())
}

#[test]
fn naming_the_groups_own_code_is_rejected() -> TestResult {
    let e = expect_error(r#"enum LockCode @errorGroup(codes: ["locked"]) { locked }"#)?;
    assert!(
        e.contains(
            "<memory>:13:1: enum `LockCode`: @errorGroup(codes:) names `locked`, which it \
             declares itself"
        ),
        "{e}"
    );
    Ok(())
}

/// Another group's own code comes with that group, so naming it is refused
/// with the include that brings it.
#[test]
fn naming_another_groups_code_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum LockCode @errorGroup { locked }
enum FolderCode @errorGroup(codes: ["locked"]) { kind_conflict }
"#,
    )?;
    assert!(
        e.contains(
            "<memory>:15:1: enum `FolderCode`: @errorGroup(codes:) names `locked`, which \
             `LockCode` declares: a group's own code comes with its group, \
             `includes: [LockCode]`"
        ),
        "{e}"
    );
    Ok(())
}

/// An included group's own code, however deep, comes with its group and is
/// not named again. Mutation: the included-owner arm dropped, so `locked` and
/// `gone` would be held as registry codes or refused as unknown.
#[test]
fn naming_an_included_groups_own_code_is_rejected() -> TestResult {
    let e = expect_error(
        r#"
enum BaseCode @errorGroup { gone }
enum LockCode @errorGroup(includes: [BaseCode]) { locked }
enum FolderCode @errorGroup(includes: [LockCode], codes: ["locked", "gone", "x"]) {
  kind_conflict
}
"#,
    )?;
    for (code, owner) in [("locked", "LockCode"), ("gone", "BaseCode")] {
        let refusal = format!(
            "<memory>:16:1: enum `FolderCode`: @errorGroup(codes:) names `{code}`, which \
             `{owner}` declares, and `includes:` brings with its group"
        );
        assert!(e.contains(&refusal), "{refusal}\n{e}");
    }
    assert!(
        !e.contains("`x`"),
        "a code reaching it no other way is held: {e}"
    );
    Ok(())
}

/// A registry code an included group names too is accepted, as a redundant
/// include is, and held once: naming a code in a lower group never breaks a
/// group above it that names it already. Mutation: the code refused as
/// reaching the group through `includes:`, or held twice.
#[test]
fn naming_a_code_an_include_names_too_is_held_once() -> TestResult {
    let api = compile(
        r#"
enum BaseCode @errorGroup(codes: ["same"]) { gone }
enum LockCode @errorGroup(includes: [BaseCode]) { locked }
enum FolderCode @errorGroup(includes: [LockCode], codes: ["same", "x"]) { kind_conflict }
"#,
    )?;
    let ApiType::Enum(e) = api.find_type("FolderCode").ok_or("enum exists")? else {
        return Err("`FolderCode` is an enum".into());
    };
    let names: Vec<&str> = e.values.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(
        names.iter().filter(|n| **n == "same").count(),
        1,
        "{names:?}"
    );
    assert!(names.contains(&"x"), "{names:?}");
    Ok(())
}

/// Two included groups naming one registry code is a diamond, not a clash:
/// the including group holds the code once. Mutation: the de-duplication of
/// the flattened values dropped.
#[test]
fn two_includes_naming_one_code_bring_it_once() -> TestResult {
    let api = compile(
        r#"
enum AccessCode @errorGroup(codes: ["same"]) { forbidden }
enum LockCode @errorGroup(codes: ["same"]) { locked }
enum FolderCode @errorGroup(includes: [AccessCode, LockCode]) { kind_conflict }
"#,
    )?;
    let ApiType::Enum(e) = api.find_type("FolderCode").ok_or("enum exists")? else {
        return Err("`FolderCode` is an enum".into());
    };
    let same = e.values.iter().filter(|v| v.name == "same").count();
    assert_eq!(same, 1, "{:?}", e.values);
    Ok(())
}

/// A name refused as no registry code is refused for what it is in every
/// group naming it, never as one arriving through an include. Mutation: the
/// refused name counted as an included group's code.
#[test]
fn a_name_no_registry_code_is_refused_as_such_where_it_is_included() -> TestResult {
    let e = expect_error(
        r#"
enum LockCode @errorGroup(codes: ["nope"]) { locked }
enum FolderCode @errorGroup(includes: [LockCode], codes: ["nope"]) { kind_conflict }
"#,
    )?;
    for group in ["LockCode", "FolderCode"] {
        let refusal = format!(
            "enum `{group}`: @errorGroup(codes:) names `nope`, which is not a code of `ErrorCode`"
        );
        assert!(e.contains(&refusal), "{refusal}\n{e}");
    }
    assert!(!e.contains("reaches it already"), "{e}");
    Ok(())
}

#[test]
fn naming_a_code_twice_is_rejected() -> TestResult {
    let e = expect_error(r#"enum LockCode @errorGroup(codes: ["same", "same"]) { locked }"#)?;
    assert!(
        e.contains("<memory>:13:1: enum `LockCode`: @errorGroup(codes:) names `same` twice"),
        "{e}"
    );
    Ok(())
}

/// A name repeated is checked against the registry once: an unknown code
/// named twice is one "not a code" refusal beside the "twice" one. Mutation:
/// every occurrence handed on to the registry check.
#[test]
fn an_unknown_code_named_twice_is_refused_once_for_each_reason() -> TestResult {
    let e = expect_error(r#"enum LockCode @errorGroup(codes: ["nope", "nope"]) { locked }"#)?;
    assert_eq!(
        e.matches("which is not a code of `ErrorCode`").count(),
        1,
        "{e}"
    );
    assert_eq!(e.matches("names `nope` twice").count(), 1, "{e}");
    Ok(())
}

#[test]
fn naming_internal_error_is_rejected() -> TestResult {
    let e = expect_error(r#"enum LockCode @errorGroup(codes: ["internal_error"]) { locked }"#)?;
    assert!(
        e.contains(
            "<memory>:13:1: enum `LockCode`: @errorGroup(codes:) names `internal_error`, which \
             every group holds already, as the code it answers for one it lacks"
        ),
        "{e}"
    );
    assert_eq!(e.matches("internal_error").count(), 1, "reported once: {e}");
    Ok(())
}

#[test]
fn named_codes_written_bare_are_rejected() -> TestResult {
    let e = expect_error("enum LockCode @errorGroup(codes: [same]) { locked }")?;
    assert!(
        e.contains(
            "enum `LockCode`: @errorGroup(codes:) must be a list of `ErrorCode` codes written \
             as strings"
        ),
        "{e}"
    );
    Ok(())
}

/// The code a role check answers with may come from a group `@throws`
/// names, as from `codes:`; without either, the message says both ways.
#[test]
fn a_group_holding_the_role_code_answers_for_the_role_check() -> TestResult {
    let sdl = |throws: &str| {
        format!(
            "scalar UUID
enum ErrorCode {{ invalid_body internal_error }}
enum Role @roles {{ reader }}
enum AuthCode @errorGroup {{ role_required }}
input I {{ id: UUID! }}
type O {{ id: UUID! }}
type Users @service {{
  get(input: I!): O! @query @auth(require: session, role: reader) {throws}
}}
"
        )
    };
    graphql_rpcgen::compile_str(&sdl("@throws(groups: [AuthCode])"))?;
    let e = match graphql_rpcgen::compile_str(&sdl("")) {
        Ok(_) => return Err("a role check nothing answers for must be refused".into()),
        Err(e) => e.to_string(),
    };
    assert!(
        e.contains(
            "`Users.get`: @auth(role:) is checked before the handler, so @throws must list \
             `role_required` in `codes:` or name a group holding it in `groups:`"
        ),
        "{e}"
    );
    Ok(())
}
