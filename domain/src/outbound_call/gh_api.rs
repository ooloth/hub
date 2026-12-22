use crate::shell_words::Word;

/// A `gh api` call read the way `gh` reads its arguments, so a flag's value is never taken for
/// the endpoint and a flag hub does not know is never taken for nothing.
///
/// The flags are those `gh api --help` lists in gh 2.106.0.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct GhApiCall {
    /// The first word that is neither a flag nor a flag's value.
    endpoint: Option<String>,
    /// The method `-X`/`--method` names, as written.
    method: Option<String>,
    body: ApiBody,
    /// Why hub cannot tell what the call does, if it cannot.
    unreadable: Option<Unreadable>,
}

/// What the call sends as its body. Without a method, `gh` sends a POST exactly when there is one.
#[derive(Clone, Debug, Eq, PartialEq)]
enum ApiBody {
    None,
    /// Fields from `-f`/`-F`, each `key=value` as written, with whether the shell expands it.
    Fields(Vec<Word>),
    /// A body read from `--input`, which hub cannot see. With fields too, `gh` sends the fields as
    /// the query string and this as the body.
    Input,
}

/// Why hub cannot tell what a `gh api` call does.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Unreadable {
    /// A flag hub does not know, which could take a value or change the method.
    UnknownFlag(String),
    /// A word the shell expands without quotes, which can split into flags.
    UnquotedExpansion,
}

/// A flag `gh api` takes, by what follows it.
enum Flag {
    Value(FlagWithValue),
    Boolean,
}

/// The flags whose value hub reads.
#[derive(Clone, Copy)]
enum FlagWithValue {
    Method,
    Field,
    Input,
    /// A flag whose value hub skips, such as a header or a `--jq` filter.
    Other,
}

impl GhApiCall {
    /// Reads the words after `gh api`.
    pub(super) fn parse(args: &[Word]) -> Self {
        let mut call = Self {
            endpoint: None,
            method: None,
            body: ApiBody::None,
            unreadable: None,
        };
        let mut words = args.iter();
        while let Some(word) = words.next() {
            if word.expands && !word.quoted {
                call.unreadable = Some(Unreadable::UnquotedExpansion);
            }
            let text = word.text.as_str();
            if let Some(long) = text.strip_prefix("--") {
                let (name, joined) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (long, None),
                };
                match (long_flag(name), joined) {
                    (Some(Flag::Value(flag)), Some(value)) => call.take(flag, word, value),
                    (Some(Flag::Value(flag)), None) => {
                        if let Some(next) = words.next() {
                            call.take_word(flag, next);
                        }
                    }
                    (Some(Flag::Boolean), None | Some("true" | "false")) => {}
                    _ => call.unknown(text),
                }
            } else if let Some(cluster) = text.strip_prefix('-') {
                if cluster.is_empty() {
                    call.unknown(text);
                }
                for (at, letter) in cluster.char_indices() {
                    match short_flag(letter) {
                        Some(Flag::Boolean) => {}
                        Some(Flag::Value(flag)) => {
                            let rest = &cluster[at + letter.len_utf8()..];
                            if !rest.is_empty() {
                                call.take(flag, word, rest);
                            } else if let Some(next) = words.next() {
                                call.take_word(flag, next);
                            }
                            break;
                        }
                        None => {
                            call.unknown(text);
                            break;
                        }
                    }
                }
            } else if call.endpoint.is_none() {
                call.endpoint = Some(text.to_string());
            }
        }
        call
    }

    /// Whether the call may send something: hub cannot read it, it names a method other than GET
    /// or HEAD, or it has a body and names no method, unless it is a GraphQL query that changes
    /// nothing.
    pub(super) fn sends(&self) -> bool {
        if self.unreadable.is_some() {
            return true;
        }
        if self.is_graphql_read() {
            return false;
        }
        match &self.method {
            Some(method) => {
                !(method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD"))
            }
            None => self.body != ApiBody::None,
        }
    }

    /// Whether the call is a GraphQL query that changes nothing: it goes to the `graphql`
    /// endpoint, its body is fields, and each `query` field is written out, read from no file and
    /// holds no `mutation`.
    fn is_graphql_read(&self) -> bool {
        if self.endpoint.as_deref() != Some("graphql") {
            return false;
        }
        let ApiBody::Fields(fields) = &self.body else {
            return false;
        };
        let queries: Vec<&Word> = fields
            .iter()
            .filter(|field| field.text.starts_with("query="))
            .collect();
        !queries.is_empty()
            && queries.iter().all(|field| {
                let query = field.text.trim_start_matches("query=");
                !field.expands
                    && !query.starts_with('@')
                    && !query
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .any(|token| token == "mutation")
            })
    }

    /// Records `flag`'s value `value`, written inside `word`.
    fn take(&mut self, flag: FlagWithValue, word: &Word, value: &str) {
        match flag {
            FlagWithValue::Method => self.method = Some(value.to_string()),
            FlagWithValue::Field => {
                let field = Word {
                    text: value.to_string(),
                    expands: word.expands,
                    quoted: word.quoted,
                };
                match &mut self.body {
                    ApiBody::Fields(fields) => fields.push(field),
                    ApiBody::None => self.body = ApiBody::Fields(vec![field]),
                    ApiBody::Input => {}
                }
            }
            FlagWithValue::Input => self.body = ApiBody::Input,
            FlagWithValue::Other => {}
        }
    }

    /// Records `flag`'s value, the whole of `word`.
    fn take_word(&mut self, flag: FlagWithValue, word: &Word) {
        if word.expands && !word.quoted {
            self.unreadable = Some(Unreadable::UnquotedExpansion);
        }
        self.take(flag, word, &word.text);
    }

    fn unknown(&mut self, flag: &str) {
        self.unreadable = Some(Unreadable::UnknownFlag(flag.to_string()));
    }
}

fn long_flag(name: &str) -> Option<Flag> {
    let flag = match name {
        "method" => Flag::Value(FlagWithValue::Method),
        "field" | "raw-field" => Flag::Value(FlagWithValue::Field),
        "input" => Flag::Value(FlagWithValue::Input),
        "cache" | "header" | "hostname" | "jq" | "preview" | "template" => {
            Flag::Value(FlagWithValue::Other)
        }
        "allow-escape-sequences" | "include" | "paginate" | "silent" | "slurp" | "verbose" => {
            Flag::Boolean
        }
        _ => return None,
    };
    Some(flag)
}

const fn short_flag(letter: char) -> Option<Flag> {
    let flag = match letter {
        'X' => Flag::Value(FlagWithValue::Method),
        'f' | 'F' => Flag::Value(FlagWithValue::Field),
        'H' | 'q' | 'p' | 't' => Flag::Value(FlagWithValue::Other),
        'i' => Flag::Boolean,
        _ => return None,
    };
    Some(flag)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::shell_words::ShellWords;

    fn parse(args: &str) -> GhApiCall {
        GhApiCall::parse(&ShellWords::split(args).unwrap().words)
    }

    #[rstest]
    #[case::after_a_cluster_ending_in_the_method(
        "-iX PUT repos/o/r/pulls/5/merge",
        "repos/o/r/pulls/5/merge"
    )]
    #[case::after_a_cluster_holding_the_method(
        "-iXPUT repos/o/r/pulls/5/merge",
        "repos/o/r/pulls/5/merge"
    )]
    #[case::after_a_preview_value("-p graphql repos/o/r", "repos/o/r")]
    #[case::after_a_joined_long_value("--jq=.x repos/o/r", "repos/o/r")]
    #[case::before_its_flags("repos/o/r -H 'Accept: x' -q .body", "repos/o/r")]
    fn the_endpoint_is_the_first_word_no_flag_takes(#[case] args: &str, #[case] endpoint: &str) {
        assert_eq!(parse(args).endpoint.as_deref(), Some(endpoint));
    }

    #[rstest]
    #[case::separate("-iX PUT x", "PUT")]
    #[case::joined_in_a_cluster("-iXPUT x", "PUT")]
    #[case::long_with_equals("--method=PATCH x", "PATCH")]
    fn the_method_is_read_wherever_it_is_written(#[case] args: &str, #[case] method: &str) {
        assert_eq!(parse(args).method.as_deref(), Some(method));
    }

    #[rstest]
    #[case::unknown_long_flag("--some-unknown-flag x", Unreadable::UnknownFlag("--some-unknown-flag".to_string()))]
    #[case::unknown_letter_in_a_cluster("-iZ x", Unreadable::UnknownFlag("-iZ".to_string()))]
    #[case::boolean_with_a_value("--paginate=yes x", Unreadable::UnknownFlag("--paginate=yes".to_string()))]
    #[case::unquoted_expansion("x $ARGS", Unreadable::UnquotedExpansion)]
    #[case::unquoted_expansion_as_a_value("x -H $H", Unreadable::UnquotedExpansion)]
    fn a_call_hub_cannot_read_says_why(#[case] args: &str, #[case] why: Unreadable) {
        assert_eq!(parse(args).unreadable, Some(why));
    }
}
