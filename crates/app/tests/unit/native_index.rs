use super::*;

#[test]
fn prop_native_index_preserves_order_kind_and_name_multiplicity() {
    let names = ["app", "App", "APP", "tool", "tap/tool", "@org/x"];
    let kinds = [Kind::Formula, Kind::Cask, Kind::Npm, Kind::Pnpm];
    crate::prop_tests::property::check_prop(
        "inventory vs linear selection",
        1008,
        80,
        |r| {
            (0..r.range(36))
                .map(|_| (r.range(kinds.len()), r.range(names.len())))
                .collect::<Vec<_>>()
        },
        |input| {
            for manager in [Manager::Brew, Manager::Npm, Manager::Pnpm] {
                let records = input
                    .iter()
                    .enumerate()
                    .map(|(i, &(k, n))| {
                        let key = ObjectKey::new(manager.name(), names[n], "/example");
                        Record::new(kinds[k], key, names[n], &i.to_string(), PathBuf::new())
                    })
                    .collect();
                let head = (manager, PathBuf::new(), Launch::direct(manager.bin()));
                let snapshot = Snapshot::new(head, (vec![], records, vec![]), None);
                for kind in kinds {
                    let scope = Scope(PathBuf::new(), kind);
                    for name in names {
                        let linear = snapshot.records.iter().filter(|r| {
                            r.kind == kind
                                && match manager {
                                    Manager::Brew => r.name.eq_ignore_ascii_case(name),
                                    _ => r.name == name,
                                }
                        });
                        if !snapshot.matches(&scope, name).eq(linear) {
                            return Err(format!("{manager:?} {kind:?} {name}"));
                        }
                    }
                }
            }
            Ok(())
        },
    );
}
