# Stands in for the test library of git's own test suite. It builds the
# repositories that a test script sets up, and skips the tests themselves.
# run.py puts this in place of `. ./test-lib.sh`.

git() {
	command git -c user.name=b -c user.email=b@localhost -c commit.gpgSign=false \
		-c init.defaultBranch=main -c core.hooksPath=/dev/null -c core.autocrlf=false \
		-c core.excludesFile= -c advice.detachedHead=false "$@"
}
test_tick() { :; }
test_done() { :; }
test_when_finished() { :; }
test_have_prereq() { :; }
test_seq() { seq "$@"; }
test_write_lines() { printf '%s\n' "$@"; }
test_ln_s_add() { ln -s "$1" "$2" && git add "$2"; }
test_chmod() { chmod "$@" && git update-index --add "--chmod=$@"; }
test_commit() {
	echo "${3-$1}" >"${2-$1.t}" && git add "${2-$1.t}" && git commit -q -m "$1" && git tag "$1"
}
test_expect_success() {
	test $# = 3 && shift
	printf '%s\n' "$2" | sed -nE 's/^[[:space:]]*(test_setup_[A-Za-z0-9_]+( [A-Za-z0-9]+)*) &&$/\1/p' >setups.txt
	while read -r setup <&3; do
		folder="built/$(echo "$setup" | sed 's/^test_setup_//; s/ /-/g')"
		test -d "$folder" && continue
		mkdir -p "$folder"
		(cd "$folder" && eval "$setup") </dev/null >"$folder.log" 2>&1 || echo "$setup" >>failed.txt
	done 3<setups.txt
}
test_expect_failure() { test_expect_success "$@"; }
