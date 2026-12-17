//! What the editor knows about languages without asking a language server:
//! keywords, well-known globals and the members of well-known objects
//! (`console.`, `Math.`, `Vec::`…). It feeds the suggestion list when no
//! server is attached.

use editor_syntax::Lang;

/// One suggestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    pub name: &'static str,
    /// Icon letter: `f` function, `m` method, `p` property/constant, `c` class/object, `k` keyword, `v` variable.
    pub kind: char,
    pub detail: &'static str,
}

/// `name kind detail…` per line.
fn parse(table: &'static str) -> impl Iterator<Item = Known> {
    table.lines().filter_map(|l| {
        let l = l.trim();
        let (name, rest) = l.split_once(' ')?;
        let (kind, detail) = rest.split_once(' ').unwrap_or((rest, ""));
        Some(Known { name, kind: kind.chars().next()?, detail })
    })
}

fn words(list: &'static str) -> impl Iterator<Item = Known> {
    list.split_whitespace().map(|name| Known { name, kind: 'k', detail: "keyword" })
}

const JS_KEYWORDS: &str = "async await break case catch class const continue debugger default delete do else export extends false finally for function if import in instanceof let new null of return static super switch this throw true try typeof undefined var void while with yield";
const TS_KEYWORDS: &str = "abstract as declare enum implements interface is keyof namespace private protected public readonly type unknown never any";
const PY_KEYWORDS: &str = "False None True and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield";
const RUST_KEYWORDS: &str = "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while";
const GO_KEYWORDS: &str = "break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var";
const C_KEYWORDS: &str = "auto break case char const continue default do double else enum extern float for goto if inline int long register restrict return short signed sizeof static struct switch typedef union unsigned void volatile while";
const BASH_KEYWORDS: &str = "case do done elif else esac fi for function if in select then until while echo cd export local read return shift source test unset exit";

const JS_GLOBALS: &str = "
console c Console
Math c Math
JSON c JSON
Object c ObjectConstructor
Array c ArrayConstructor
Promise c PromiseConstructor
Number c NumberConstructor
String c StringConstructor
Boolean c BooleanConstructor
Date c DateConstructor
RegExp c RegExpConstructor
Map c MapConstructor
Set c SetConstructor
WeakMap c WeakMapConstructor
Symbol c SymbolConstructor
Error c ErrorConstructor
window c Window & typeof globalThis
document c Document
process c NodeJS.Process
localStorage c Storage
sessionStorage c Storage
globalThis c typeof globalThis
parseInt f (string: string, radix?: number): number
parseFloat f (string: string): number
isNaN f (number: number): boolean
setTimeout f (handler: TimerHandler, timeout?: number): number
setInterval f (handler: TimerHandler, timeout?: number): number
clearTimeout f (id?: number): void
clearInterval f (id?: number): void
fetch f (input: RequestInfo, init?: RequestInit): Promise<Response>
require f (id: string): any
structuredClone f <T>(value: T): T
queueMicrotask f (callback: VoidFunction): void
alert f (message?: any): void
module v NodeModule
exports v any
NaN p number
Infinity p number
";

const PY_GLOBALS: &str = "
print f (*values, sep=' ', end='\\n', file=None) -> None
len f (obj) -> int
range c range(stop) | range(start, stop, step)
list c list(iterable)
dict c dict(**kwargs)
set c set(iterable)
tuple c tuple(iterable)
str c str(object)
int c int(x)
float c float(x)
bool c bool(x)
open f (file, mode='r', encoding=None) -> IO
enumerate f (iterable, start=0)
zip f (*iterables)
map f (function, iterable)
filter f (function, iterable)
sorted f (iterable, key=None, reverse=False) -> list
reversed f (seq)
sum f (iterable, start=0)
min f (iterable, *, key=None)
max f (iterable, *, key=None)
abs f (x)
any f (iterable) -> bool
all f (iterable) -> bool
isinstance f (obj, classinfo) -> bool
type c type(object)
input f (prompt='') -> str
super f ()
property c property
staticmethod c staticmethod
classmethod c classmethod
Exception c Exception
ValueError c ValueError
TypeError c TypeError
KeyError c KeyError
os c module
sys c module
math c module
json c module
random c module
time c module
re c module
";

const RUST_GLOBALS: &str = "
println! f println!(\"{}\", ...)
print! f print!(\"{}\", ...)
eprintln! f eprintln!(\"{}\", ...)
format! f format!(\"{}\", ...) -> String
vec! f vec![...] -> Vec<T>
panic! f panic!(\"...\") -> !
assert! f assert!(cond)
assert_eq! f assert_eq!(left, right)
assert_ne! f assert_ne!(left, right)
debug_assert! f debug_assert!(cond)
todo! f todo!() -> !
unimplemented! f unimplemented!() -> !
unreachable! f unreachable!() -> !
dbg! f dbg!(expr)
write! f write!(dst, \"{}\", ...)
writeln! f writeln!(dst, \"{}\", ...)
matches! f matches!(expr, pattern)
Some v Option::Some(T)
None v Option::None
Ok v Result::Ok(T)
Err v Result::Err(E)
Vec c Vec<T>
String c String
Option c Option<T>
Result c Result<T, E>
Box c Box<T>
Rc c Rc<T>
Arc c Arc<T>
RefCell c RefCell<T>
Cell c Cell<T>
Mutex c Mutex<T>
HashMap c HashMap<K, V>
HashSet c HashSet<T>
BTreeMap c BTreeMap<K, V>
BTreeSet c BTreeSet<T>
VecDeque c VecDeque<T>
Default c trait Default
Clone c trait Clone
Debug c trait Debug
Iterator c trait Iterator
From c trait From<T>
Into c trait Into<T>
std c crate
core c crate
";

const GO_GLOBALS: &str = "
fmt c package
strings c package
strconv c package
os c package
errors c package
time c package
sort c package
sync c package
bufio c package
io c package
append f func append(slice []T, elems ...T) []T
len f func len(v T) int
cap f func cap(v T) int
make f func make(t Type, size ...int) Type
new f func new(Type) *Type
panic f func panic(v any)
recover f func recover() any
delete f func delete(m map[K]V, key K)
copy f func copy(dst, src []T) int
string c string
int c int
bool c bool
error c error
nil v nil
true v bool
false v bool
";

const C_GLOBALS: &str = "
printf f int printf(const char *format, ...)
scanf f int scanf(const char *format, ...)
malloc f void *malloc(size_t size)
calloc f void *calloc(size_t n, size_t size)
realloc f void *realloc(void *ptr, size_t size)
free f void free(void *ptr)
strlen f size_t strlen(const char *s)
strcpy f char *strcpy(char *dst, const char *src)
strcmp f int strcmp(const char *a, const char *b)
memcpy f void *memcpy(void *dst, const void *src, size_t n)
memset f void *memset(void *s, int c, size_t n)
fopen f FILE *fopen(const char *path, const char *mode)
fclose f int fclose(FILE *stream)
puts f int puts(const char *s)
exit f void exit(int status)
NULL v ((void *)0)
";

fn table(lang: Lang) -> (&'static [&'static str], &'static str) {
    match lang {
        Lang::JavaScript => (&[JS_KEYWORDS], JS_GLOBALS),
        Lang::TypeScript | Lang::Tsx => (&[JS_KEYWORDS, TS_KEYWORDS], JS_GLOBALS),
        Lang::Python => (&[PY_KEYWORDS], PY_GLOBALS),
        Lang::Rust => (&[RUST_KEYWORDS], RUST_GLOBALS),
        Lang::Go => (&[GO_KEYWORDS], GO_GLOBALS),
        Lang::C => (&[C_KEYWORDS], C_GLOBALS),
        Lang::Bash => (&[BASH_KEYWORDS], ""),
        _ => (&[], ""),
    }
}

/// Keywords and well-known names of `lang`, for suggestions at the start of an expression.
pub fn globals(lang: Lang) -> Vec<Known> {
    let (kw, globals) = table(lang);
    kw.iter().flat_map(|k| words(k)).chain(parse(globals)).collect()
}

const CONSOLE: &str = "
log m (...data: any[]): void
error m (...data: any[]): void
warn m (...data: any[]): void
info m (...data: any[]): void
debug m (...data: any[]): void
table m (tabularData: any, properties?: string[]): void
dir m (item?: any, options?: any): void
dirxml m (...data: any[]): void
group m (...data: any[]): void
groupCollapsed m (...data: any[]): void
groupEnd m (): void
time m (label?: string): void
timeEnd m (label?: string): void
timeLog m (label?: string, ...data: any[]): void
assert m (condition?: boolean, ...data: any[]): void
clear m (): void
count m (label?: string): void
countReset m (label?: string): void
trace m (...data: any[]): void
";

const MATH: &str = "
PI p number
E p number
LN2 p number
LN10 p number
LOG2E p number
LOG10E p number
SQRT2 p number
SQRT1_2 p number
abs m (x: number): number
acos m (x: number): number
asin m (x: number): number
atan m (x: number): number
atan2 m (y: number, x: number): number
cbrt m (x: number): number
ceil m (x: number): number
cos m (x: number): number
exp m (x: number): number
floor m (x: number): number
hypot m (...values: number[]): number
log m (x: number): number
log2 m (x: number): number
log10 m (x: number): number
max m (...values: number[]): number
min m (...values: number[]): number
pow m (x: number, y: number): number
random m (): number
round m (x: number): number
sign m (x: number): number
sin m (x: number): number
sqrt m (x: number): number
tan m (x: number): number
trunc m (x: number): number
";

const JSON_: &str = "
parse m (text: string, reviver?: (key: string, value: any) => any): any
stringify m (value: any, replacer?: any, space?: string | number): string
";

const OBJECT: &str = "
assign m (target: object, ...sources: any[]): any
create m (o: object | null, properties?: PropertyDescriptorMap): any
defineProperty m (o: any, p: PropertyKey, attributes: PropertyDescriptor): any
entries m (o: {}): [string, any][]
freeze m <T>(o: T): Readonly<T>
fromEntries m (entries: Iterable<readonly [PropertyKey, any]>): any
getOwnPropertyNames m (o: any): string[]
getPrototypeOf m (o: any): any
is m (value1: any, value2: any): boolean
isFrozen m (o: any): boolean
keys m (o: object): string[]
seal m <T>(o: T): T
values m (o: {}): any[]
";

const ARRAY: &str = "
isArray m (arg: any): arg is any[]
from m <T>(iterable: Iterable<T> | ArrayLike<T>): T[]
of m <T>(...items: T[]): T[]
";

const PROMISE: &str = "
all m <T>(values: Iterable<T | PromiseLike<T>>): Promise<Awaited<T>[]>
allSettled m <T>(values: Iterable<T | PromiseLike<T>>): Promise<PromiseSettledResult<Awaited<T>>[]>
any m <T>(values: Iterable<T | PromiseLike<T>>): Promise<Awaited<T>>
race m <T>(values: Iterable<T | PromiseLike<T>>): Promise<Awaited<T>>
reject m <T = never>(reason?: any): Promise<T>
resolve m <T>(value: T): Promise<Awaited<T>>
";

const NUMBER: &str = "
EPSILON p number
MAX_SAFE_INTEGER p number
MAX_VALUE p number
MIN_SAFE_INTEGER p number
MIN_VALUE p number
NaN p number
NEGATIVE_INFINITY p number
POSITIVE_INFINITY p number
isFinite m (number: unknown): boolean
isInteger m (number: unknown): boolean
isNaN m (number: unknown): boolean
isSafeInteger m (number: unknown): boolean
parseFloat m (string: string): number
parseInt m (string: string, radix?: number): number
";

const STRING: &str = "
fromCharCode m (...codes: number[]): string
fromCodePoint m (...codePoints: number[]): string
raw m (template: TemplateStringsArray, ...substitutions: any[]): string
";

const DATE: &str = "
now m (): number
parse m (s: string): number
UTC m (year: number, monthIndex?: number, ...): number
";

const DOCUMENT: &str = "
body p HTMLElement
head p HTMLHeadElement
title p string
cookie p string
documentElement p HTMLElement
forms p HTMLCollectionOf<HTMLFormElement>
addEventListener m (type: string, listener: EventListener): void
createElement m (tagName: string): HTMLElement
createTextNode m (data: string): Text
getElementById m (elementId: string): HTMLElement | null
getElementsByClassName m (classNames: string): HTMLCollectionOf<Element>
getElementsByTagName m (qualifiedName: string): HTMLCollectionOf<Element>
querySelector m (selectors: string): Element | null
querySelectorAll m (selectors: string): NodeListOf<Element>
removeEventListener m (type: string, listener: EventListener): void
";

const WINDOW: &str = "
document p Document
location p Location
history p History
navigator p Navigator
localStorage p Storage
sessionStorage p Storage
innerWidth p number
innerHeight p number
alert m (message?: any): void
addEventListener m (type: string, listener: EventListener): void
clearInterval m (id?: number): void
clearTimeout m (id?: number): void
close m (): void
confirm m (message?: string): boolean
fetch m (input: RequestInfo, init?: RequestInit): Promise<Response>
open m (url?: string, target?: string): Window | null
prompt m (message?: string, default?: string): string | null
removeEventListener m (type: string, listener: EventListener): void
setInterval m (handler: TimerHandler, timeout?: number): number
setTimeout m (handler: TimerHandler, timeout?: number): number
";

const PROCESS: &str = "
argv p string[]
env p ProcessEnv
pid p number
platform p Platform
stdin p ReadStream
stdout p WriteStream
stderr p WriteStream
version p string
cwd m (): string
exit m (code?: number): never
nextTick m (callback: Function, ...args: any[]): void
on m (event: string, listener: Function): this
uptime m (): number
";

const STORAGE: &str = "
length p number
clear m (): void
getItem m (key: string): string | null
key m (index: number): string | null
removeItem m (key: string): void
setItem m (key: string, value: string): void
";

const PY_OS: &str = "
path p module
environ p os._Environ[str]
sep p str
getcwd f () -> str
listdir f (path='.') -> list[str]
makedirs f (name, exist_ok=False)
mkdir f (path)
remove f (path)
rename f (src, dst)
getenv f (key, default=None)
system f (command) -> int
walk f (top)
";

const PY_SYS: &str = "
argv p list[str]
path p list[str]
platform p str
version p str
stdin p TextIO
stdout p TextIO
stderr p TextIO
exit f (status=0) -> NoReturn
";

const PY_MATH: &str = "
pi p float
e p float
inf p float
sqrt f (x) -> float
floor f (x) -> int
ceil f (x) -> int
sin f (x) -> float
cos f (x) -> float
tan f (x) -> float
log f (x, base=e) -> float
exp f (x) -> float
pow f (x, y) -> float
fabs f (x) -> float
factorial f (n) -> int
gcd f (*integers) -> int
";

const PY_JSON: &str = "
loads f (s) -> Any
dumps f (obj, indent=None) -> str
load f (fp) -> Any
dump f (obj, fp, indent=None) -> None
";

const PY_RANDOM: &str = "
random f () -> float
randint f (a, b) -> int
choice f (seq)
shuffle f (x) -> None
sample f (population, k)
seed f (a=None)
uniform f (a, b) -> float
";

const PY_TIME: &str = "
time f () -> float
sleep f (secs)
perf_counter f () -> float
strftime f (format, t=None) -> str
";

const PY_RE: &str = "
compile f (pattern, flags=0)
match f (pattern, string, flags=0)
search f (pattern, string, flags=0)
findall f (pattern, string, flags=0)
sub f (pattern, repl, string, count=0, flags=0)
split f (pattern, string, maxsplit=0)
";

const RUST_VEC: &str = "
new f () -> Vec<T>
with_capacity f (capacity: usize) -> Vec<T>
from f (s: impl Into<Vec<T>>) -> Vec<T>
";

const RUST_STRING: &str = "
new f () -> String
with_capacity f (capacity: usize) -> String
from f (s: &str) -> String
from_utf8 f (vec: Vec<u8>) -> Result<String, FromUtf8Error>
from_utf8_lossy f (v: &[u8]) -> Cow<str>
";

const RUST_COLLECTION: &str = "
new f () -> Self
with_capacity f (capacity: usize) -> Self
from f (arr: [T; N]) -> Self
default f () -> Self
";

const RUST_OPTION: &str = "
Some v Some(T)
None v None
";

const RUST_RESULT: &str = "
Ok v Ok(T)
Err v Err(E)
";

const RUST_STD: &str = "
collections c module
fmt c module
fs c module
io c module
env c module
path c module
sync c module
time c module
thread c module
mem c module
process c module
str c module
string c module
vec c module
rc c module
cell c module
cmp c module
iter c module
ops c module
convert c module
error c module
net c module
num c module
option c module
result c module
boxed c module
borrow c module
hash c module
";

const GO_FMT: &str = "
Println f func Println(a ...any) (n int, err error)
Printf f func Printf(format string, a ...any) (n int, err error)
Print f func Print(a ...any) (n int, err error)
Sprintf f func Sprintf(format string, a ...any) string
Sprint f func Sprint(a ...any) string
Sprintln f func Sprintln(a ...any) string
Errorf f func Errorf(format string, a ...any) error
Fprintf f func Fprintf(w io.Writer, format string, a ...any) (n int, err error)
Fprintln f func Fprintln(w io.Writer, a ...any) (n int, err error)
Sscanf f func Sscanf(str string, format string, a ...any) (n int, err error)
";

const GO_STRINGS: &str = "
Contains f func Contains(s, substr string) bool
HasPrefix f func HasPrefix(s, prefix string) bool
HasSuffix f func HasSuffix(s, suffix string) bool
Index f func Index(s, substr string) int
Join f func Join(elems []string, sep string) string
Replace f func Replace(s, old, new string, n int) string
ReplaceAll f func ReplaceAll(s, old, new string) string
Split f func Split(s, sep string) []string
ToLower f func ToLower(s string) string
ToUpper f func ToUpper(s string) string
TrimSpace f func TrimSpace(s string) string
Trim f func Trim(s, cutset string) string
Builder c type Builder
Fields f func Fields(s string) []string
Repeat f func Repeat(s string, count int) string
";

const GO_OS: &str = "
Args p []string
Exit f func Exit(code int)
Getenv f func Getenv(key string) string
ReadFile f func ReadFile(name string) ([]byte, error)
WriteFile f func WriteFile(name string, data []byte, perm FileMode) error
Open f func Open(name string) (*File, error)
Create f func Create(name string) (*File, error)
Stdin p *File
Stdout p *File
Stderr p *File
";

const GO_ERRORS: &str = "
New f func New(text string) error
Is f func Is(err, target error) bool
As f func As(err error, target any) bool
Unwrap f func Unwrap(err error) error
";

const GO_STRCONV: &str = "
Atoi f func Atoi(s string) (int, error)
Itoa f func Itoa(i int) string
ParseInt f func ParseInt(s string, base int, bitSize int) (int64, error)
ParseFloat f func ParseFloat(s string, bitSize int) (float64, error)
ParseBool f func ParseBool(str string) (bool, error)
FormatInt f func FormatInt(i int64, base int) string
Quote f func Quote(s string) string
";

const GO_TIME: &str = "
Now f func Now() Time
Since f func Since(t Time) Duration
Sleep f func Sleep(d Duration)
Second p Duration
Millisecond p Duration
Minute p Duration
Hour p Duration
After f func After(d Duration) <-chan Time
";

/// What follows `receiver` plus a member separator (`.` or `::`), when known.
pub fn members(lang: Lang, receiver: &str) -> Option<Vec<Known>> {
    let t: &'static str = match lang {
        Lang::JavaScript | Lang::TypeScript | Lang::Tsx => match receiver {
            "console" => CONSOLE,
            "Math" => MATH,
            "JSON" => JSON_,
            "Object" => OBJECT,
            "Array" => ARRAY,
            "Promise" => PROMISE,
            "Number" => NUMBER,
            "String" => STRING,
            "Date" => DATE,
            "document" => DOCUMENT,
            "window" | "globalThis" => WINDOW,
            "process" => PROCESS,
            "localStorage" | "sessionStorage" => STORAGE,
            _ => return None,
        },
        Lang::Python => match receiver {
            "os" => PY_OS,
            "sys" => PY_SYS,
            "math" => PY_MATH,
            "json" => PY_JSON,
            "random" => PY_RANDOM,
            "time" => PY_TIME,
            "re" => PY_RE,
            _ => return None,
        },
        Lang::Rust => match receiver {
            "Vec" => RUST_VEC,
            "String" => RUST_STRING,
            "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet" | "VecDeque" | "Box" | "Rc" | "Arc" | "RefCell" | "Cell" | "Mutex" => RUST_COLLECTION,
            "Option" => RUST_OPTION,
            "Result" => RUST_RESULT,
            "std" | "core" => RUST_STD,
            _ => return None,
        },
        Lang::Go => match receiver {
            "fmt" => GO_FMT,
            "strings" => GO_STRINGS,
            "os" => GO_OS,
            "errors" => GO_ERRORS,
            "strconv" => GO_STRCONV,
            "time" => GO_TIME,
            _ => return None,
        },
        _ => return None,
    };
    Some(parse(t).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_has_the_usual_methods_with_signatures() {
        let m = members(Lang::JavaScript, "console").unwrap();
        for want in ["log", "error", "warn", "info", "table", "time", "group"] {
            assert!(m.iter().any(|k| k.name == want), "{want}");
        }
        let log = m.iter().find(|k| k.name == "log").unwrap();
        assert_eq!((log.kind, log.detail), ('m', "(...data: any[]): void"));
    }

    #[test]
    fn typescript_shares_the_javascript_tables_and_adds_keywords() {
        assert!(members(Lang::TypeScript, "Math").is_some());
        assert!(globals(Lang::TypeScript).iter().any(|k| k.name == "interface"));
        assert!(!globals(Lang::JavaScript).iter().any(|k| k.name == "interface"));
    }

    #[test]
    fn unknown_receivers_and_languages_give_nothing() {
        assert!(members(Lang::JavaScript, "myObject").is_none());
        assert!(members(Lang::Json, "console").is_none());
        assert!(globals(Lang::Toml).is_empty());
    }

    #[test]
    fn every_table_line_parses_into_a_name_and_a_kind() {
        for lang in [Lang::JavaScript, Lang::Python, Lang::Rust, Lang::Go, Lang::C, Lang::Bash] {
            let g = globals(lang);
            assert!(!g.is_empty());
            assert!(g.iter().all(|k| !k.name.is_empty() && "fmpckv".contains(k.kind)), "{lang:?}");
        }
        for (lang, r) in [(Lang::Python, "os"), (Lang::Rust, "std"), (Lang::Go, "fmt"), (Lang::JavaScript, "window")] {
            assert!(members(lang, r).unwrap().iter().all(|k| "fmpckv".contains(k.kind)));
        }
    }

    #[test]
    fn names_are_unique_within_a_list() {
        for lang in [Lang::JavaScript, Lang::TypeScript, Lang::Python, Lang::Rust, Lang::Go, Lang::C] {
            let mut seen = std::collections::HashSet::new();
            for k in globals(lang) {
                assert!(seen.insert(k.name), "{lang:?}: duplicate {}", k.name);
            }
        }
    }
}
