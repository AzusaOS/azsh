//! `shopt`: the shell's optional behaviors, as bash names them.
//!
//! Every option bash 5.3 lists is stored and reported; the ones azsh
//! implements change what it does (`extglob`, `globstar`, `nullglob`,
//! `failglob`, `dotglob`, `nocaseglob`, `nocasematch`, `globskipdots`...).
//! `shopt -o` reads and sets the `set -o` options.

use crate::glob::MatchOpts;
use crate::shell::{Exec, Shell, lossy};
use crate::sys;

macro_rules! shopt_options {
    ($($field:ident = $name:literal, $default:expr;)*) => {
        /// The `shopt` options.
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct ShoptOptions {
            $(
                #[doc = concat!("`", $name, "`")]
                pub $field: bool,
            )*
        }

        impl Default for ShoptOptions {
            fn default() -> Self {
                ShoptOptions { $($field: $default,)* }
            }
        }

        impl ShoptOptions {
            /// `array_expand_once` and its older spelling select one option.
            pub(crate) fn set(&mut self, name: &[u8], value: bool) -> bool {
                if matches!(name, b"array_expand_once" | b"assoc_expand_once") {
                    self.array_expand_once = value;
                    self.assoc_expand_once = value;
                    true
                } else if let Some(flag) = self.get_mut(name) {
                    *flag = value;
                    true
                } else {
                    false
                }
            }

            /// The names of all options, sorted as `shopt` lists them.
            pub const NAMES: &'static [&'static str] = &[$($name,)*];

            /// The flag called `name`.
            pub fn get_mut(&mut self, name: &[u8]) -> Option<&mut bool> {
                match name {
                    $(n if n == $name.as_bytes() => Some(&mut self.$field),)*
                    _ => None,
                }
            }

            /// The value of the flag called `name`.
            pub fn get(&self, name: &[u8]) -> Option<bool> {
                match name {
                    $(n if n == $name.as_bytes() => Some(self.$field),)*
                    _ => None,
                }
            }
        }
    };
}

shopt_options! {
    array_expand_once = "array_expand_once", false;
    assoc_expand_once = "assoc_expand_once", false;
    autocd = "autocd", false;
    bash_source_fullpath = "bash_source_fullpath", false;
    cdable_vars = "cdable_vars", false;
    cdspell = "cdspell", false;
    checkhash = "checkhash", false;
    checkjobs = "checkjobs", false;
    checkwinsize = "checkwinsize", true;
    cmdhist = "cmdhist", true;
    compat31 = "compat31", false;
    compat32 = "compat32", false;
    compat40 = "compat40", false;
    compat41 = "compat41", false;
    compat42 = "compat42", false;
    compat43 = "compat43", false;
    compat44 = "compat44", false;
    complete_fullquote = "complete_fullquote", true;
    direxpand = "direxpand", false;
    dirspell = "dirspell", false;
    dotglob = "dotglob", false;
    execfail = "execfail", false;
    expand_aliases = "expand_aliases", false;
    extdebug = "extdebug", false;
    extglob = "extglob", false;
    extquote = "extquote", true;
    failglob = "failglob", false;
    force_fignore = "force_fignore", true;
    globasciiranges = "globasciiranges", true;
    globskipdots = "globskipdots", true;
    globstar = "globstar", false;
    gnu_errfmt = "gnu_errfmt", false;
    histappend = "histappend", false;
    histreedit = "histreedit", false;
    histverify = "histverify", false;
    hostcomplete = "hostcomplete", true;
    huponexit = "huponexit", false;
    inherit_errexit = "inherit_errexit", false;
    interactive_comments = "interactive_comments", true;
    lastpipe = "lastpipe", false;
    lithist = "lithist", false;
    localvar_inherit = "localvar_inherit", false;
    localvar_unset = "localvar_unset", false;
    login_shell = "login_shell", false;
    mailwarn = "mailwarn", false;
    no_empty_cmd_completion = "no_empty_cmd_completion", false;
    nocaseglob = "nocaseglob", false;
    nocasematch = "nocasematch", false;
    noexpand_translation = "noexpand_translation", false;
    nullglob = "nullglob", false;
    patsub_replacement = "patsub_replacement", true;
    progcomp = "progcomp", true;
    progcomp_alias = "progcomp_alias", false;
    promptvars = "promptvars", true;
    restricted_shell = "restricted_shell", false;
    shift_verbose = "shift_verbose", false;
    sourcepath = "sourcepath", true;
    varredir_close = "varredir_close", false;
    xpg_echo = "xpg_echo", false;
}

impl ShoptOptions {
    /// How `case` and `${v#pat}` match patterns.
    pub fn match_opts(&self) -> MatchOpts {
        MatchOpts {
            extglob: self.extglob,
            nocase: self.nocasematch,
            ..MatchOpts::default()
        }
    }
}

/// The `set -o` options in `shopt -o`'s order, with azsh's value of each
/// (`None` for those `set -o` does not know).
fn set_o_list(sh: &Shell) -> Vec<(&'static str, bool)> {
    [
        "allexport",
        "braceexpand",
        "emacs",
        "errexit",
        "errtrace",
        "functrace",
        "hashall",
        "histexpand",
        "history",
        "ignoreeof",
        "interactive-comments",
        "keyword",
        "monitor",
        "noclobber",
        "noexec",
        "noglob",
        "nolog",
        "notify",
        "nounset",
        "onecmd",
        "physical",
        "pipefail",
        "posix",
        "privileged",
        "verbose",
        "vi",
        "xtrace",
    ]
    .into_iter()
    .map(|n| (n, crate::builtins::option_is_set(sh, n.as_bytes())))
    .collect()
}

fn line(name: &str, on: bool, o_mode: bool, print: bool) -> String {
    let v = if on { "on" } else { "off" };
    match (print, o_mode) {
        (true, true) => format!("set {}o {name}\n", if on { '-' } else { '+' }),
        (true, false) => format!("shopt {} {name}\n", if on { "-s" } else { "-u" }),
        (false, true) => format!("{name:<15}\t{v}\n"),
        (false, false) => format!("{name:<20}\t{v}\n"),
    }
}

const USAGE: &str = "shopt: usage: shopt [-pqsu] [-o] [optname ...]";

/// The `shopt` builtin.
pub fn shopt(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let (mut set, mut unset, mut print, mut quiet, mut o_mode) =
        (false, false, false, false, false);
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b's' => set = true,
                b'u' => unset = true,
                b'p' => print = true,
                b'q' => quiet = true,
                b'o' => o_mode = true,
                _ => {
                    sh.error(format!("shopt: -{}: invalid option", c as char));
                    let _ = sys::write_all(2, format!("{USAGE}\n").as_bytes());
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let names = &a[i..];
    if set && unset {
        sh.error("shopt: cannot set and unset shell options simultaneously");
        return Ok(1);
    }

    let mut buf = String::new();
    let mut status = 0;
    if set || unset {
        if names.is_empty() {
            // List the options that are on (-s) or off (-u).
            for (n, v) in all(sh, o_mode) {
                if v == set && !quiet {
                    buf.push_str(&line(n, v, o_mode, print));
                }
            }
        } else {
            for n in names {
                if o_mode {
                    let flag = if set { b"-o".to_vec() } else { b"+o".to_vec() };
                    if !set_o_list(sh)
                        .iter()
                        .any(|(x, _)| x.as_bytes() == n.as_slice())
                    {
                        sh.error(format!("shopt: {}: invalid option name", lossy(n)));
                        status = 1;
                        continue;
                    }
                    if let Some(setb) = crate::builtins::special(b"set")
                        && setb(sh, &[b"set".to_vec(), flag, n.clone()]) != Ok(0)
                    {
                        status = 1;
                    }
                } else {
                    match n.as_slice() {
                        b"extdebug" => sh.set_extdebug(set),
                        // Read-only: they tell how the shell started.
                        b"login_shell" | b"restricted_shell" => {}
                        name if sh.shopt.set(name, set) => {}
                        _ => {
                            sh.error(format!("shopt: {}: invalid shell option name", lossy(n)));
                            status = 1;
                        }
                    }
                }
            }
        }
    } else if names.is_empty() {
        if !quiet {
            for (n, v) in all(sh, o_mode) {
                buf.push_str(&line(n, v, o_mode, print));
            }
        }
    } else {
        let list = all(sh, o_mode);
        for n in names {
            match list.iter().find(|(x, _)| x.as_bytes() == n.as_slice()) {
                Some(&(name, v)) => {
                    if !v {
                        status = 1;
                    }
                    if !quiet {
                        // Named options are listed in the wide format,
                        // `-o` ones too.
                        buf.push_str(&line(name, v, o_mode && print, print));
                    }
                }
                None => {
                    let what = if o_mode {
                        "invalid option name"
                    } else {
                        "invalid shell option name"
                    };
                    sh.error(format!("shopt: {}: {what}", lossy(n)));
                    status = 1;
                }
            }
        }
    }
    if !buf.is_empty() && sys::write_all(1, buf.as_bytes()).is_err() {
        return Ok(1);
    }
    Ok(status)
}

fn all(sh: &Shell, o_mode: bool) -> Vec<(&'static str, bool)> {
    if o_mode {
        set_o_list(sh)
    } else {
        ShoptOptions::NAMES
            .iter()
            .map(|n| (*n, sh.shopt.get(n.as_bytes()).unwrap_or(false)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sorted_and_reachable() {
        let mut sorted = ShoptOptions::NAMES.to_vec();
        sorted.sort();
        assert_eq!(sorted, ShoptOptions::NAMES);
        let mut o = ShoptOptions::default();
        for n in ShoptOptions::NAMES {
            assert!(o.get_mut(n.as_bytes()).is_some());
        }
        assert!(o.get(b"sourcepath").unwrap());
        assert!(!o.get(b"extglob").unwrap());
        *o.get_mut(b"extglob").unwrap() = true;
        assert!(o.extglob);
        assert!(o.get(b"nope").is_none());
    }
}
