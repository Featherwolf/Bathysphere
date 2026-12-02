# SPDX-License-Identifier: GPL-2.0-or-later
#
# manifest.awk: the JSON reader and writer behind install.sh, uninstall.sh and
# bathys-verify-clean. POSIX awk only; tested with mawk, gawk and busybox awk.
#
# Always run with LC_ALL=C, so every string is a string of bytes. The shell scripts load this
# file into a variable once and pass it as the program text (awk "$prog"), so it keeps working
# after uninstall.sh has deleted the installed copy. Keep it under 128 KiB (one argument).
#
# Usage: LC_ALL=C awk -v mode=<mode> "$prog" < input
#
#   manifest    Read an install manifest and print shell assignments for eval (see below).
#   write       Read an install manifest (or nothing) and print a new one: entries listed in
#               ENVIRON["BATHYS_M_DEL"] (one path per line) removed, entries listed in
#               ENVIRON["BATHYS_M_ADD"] (one "<key><TAB><path>" per line, key "file", "dir" or
#               "vdf", which is {"file": <path>, "removeIf": "empty-steam-shortcuts"}) appended
#               unless an entry already records that path. The form found is kept.
#   ledger      Read a plugin's artwork ledger.json; print the number of entries, or "error".
#   flagrecord  Read hostd's steam/debug-flag.json; print shell assignments F_N, F_P<i>.
#   payload     Read PAYLOAD.sha256; print each path on its own line, or fail.
#   utf8        Check that every line of ENVIRON["BATHYS_M_CHECK"] is valid UTF-8 without
#               control characters; print "ok" or fail.
#   report      Read result lines "<status><TAB><id><TAB><path><TAB><message>" and print the
#               bathys-verify-clean JSON document (ENVIRON["BATHYS_VC_*"] give the header).
#   sdenv       Read `systemctl --user show-environment` and print shell assignments
#               BS_SDE_<name>=<value> for the variables the installer compares (see do_sdenv).
#
# Install manifest forms (SPEC §2, §9.4; the same rules as crates/bathys-doctor and hostd):
# a JSON array of entries, an object with an "entries" array, or one JSON object per line.
# Empty input is an empty array. Path entries are objects with "path", "file" or "dir"; the
# Home shortcut entry is {"shortcut": <appid>}. A path entry may carry "removeIf" (a string): the
# path is removed only when that condition holds ("empty-steam-shortcuts" for a shortcuts.vdf
# that `bathys home add` creates; "unchanged", with "sha256", for the shortcuts backup `bathys
# home` makes: removed only while the file's SHA-256 is still that one). Anything that cannot be
# decoded exactly is an error: invalid UTF-8, a lone surrogate escape, \u0000, duplicate keys, an
# entry that is not an object, an entry with two path keys or with both a path and a shortcut, a
# path, "removeIf" or "sha256" that is not a string, a shortcut that is not an integer from 0 to
# 4294967295. Objects with none of these keys are "unknown" entries: reported, kept, never acted
# on.
#
# Output of mode=manifest (single-quoted, safe for eval):
#   M_FORM=array|object|lines  M_N=<count>
#   M_K<i>=path|file|dir|shortcut|unknown  M_P<i>=<decoded path>  M_D<i>=<path for display>
#   M_S<i>=<appid>  M_X<i>=<its "removeIf", or empty>  M_H<i>=<its "sha256", or empty>
# On error: prints nothing on stdout, a reason on stderr, and exits 1.

BEGIN {
	for (i = 1; i < 256; i++) {
		c = sprintf("%c", i)
		CHR[i] = c
		ORD[c] = i
	}
	HEXD = "0123456789abcdef"
	NN = 0
	IN = ""
	NLINES = 0
}

{
	if (NLINES++ > 0)
		IN = IN "\n"
	IN = IN $0
}

END {
	if (mode == "manifest")
		exit do_manifest()
	if (mode == "write")
		exit do_write()
	if (mode == "ledger")
		exit do_ledger()
	if (mode == "flagrecord")
		exit do_flagrecord()
	if (mode == "payload")
		exit do_payload()
	if (mode == "utf8")
		exit do_utf8()
	if (mode == "report")
		exit do_report()
	if (mode == "sdenv")
		exit do_sdenv()
	printf "manifest.awk: unknown mode \"%s\"\n", mode > "/dev/stderr"
	exit 2
}

# ---------------------------------------------------------------------------------------------
# JSON parser. The text is in T (length TL), the position in P. Each value becomes a node n:
# TY[n] (obj, arr, str, num, lit), RAW0[n]/RAW1[n] (first and last byte in T), RV[n] (the raw
# token of a scalar), SVAL[n] (decoded string), CN[n] (children), CH[n,i] (child node), and for
# objects KV[n,i] (decoded key) and KR[n,i] (raw key token).
# ---------------------------------------------------------------------------------------------

function perr(msg) {
	if (ERR == "")
		ERR = msg " (byte " P ")"
	return -1
}

function newnode(type) {
	NN++
	TY[NN] = type
	CN[NN] = 0
	return NN
}

function skipws(c) {
	while (P <= TL) {
		c = substr(T, P, 1)
		if (c == " " || c == "\t" || c == "\n" || c == "\r")
			P++
		else
			break
	}
}

# Parse the whole of s as one JSON value; the node, or -1 (ERR says why).
function parse_doc(s, n) {
	T = s
	TL = length(s)
	P = 1
	ERR = ""
	DEPTH = 0
	n = pval()
	if (n < 0)
		return -1
	skipws()
	if (P <= TL)
		return perr("unexpected data after the JSON value")
	return n
}

function pval(c) {
	skipws()
	if (P > TL)
		return perr("unexpected end of the text")
	c = substr(T, P, 1)
	if (c == "{")
		return pobj()
	if (c == "[")
		return parr()
	if (c == "\"")
		return pstrnode()
	if (c == "t")
		return plit("true")
	if (c == "f")
		return plit("false")
	if (c == "n")
		return plit("null")
	if (c == "-" || (c >= "0" && c <= "9"))
		return pnum()
	return perr("unexpected character")
}

function plit(word, n) {
	if (substr(T, P, length(word)) != word)
		return perr("unknown word")
	n = newnode("lit")
	RAW0[n] = P
	RV[n] = word
	P += length(word)
	RAW1[n] = P - 1
	return n
}

function isdigit(c) {
	return c >= "0" && c <= "9"
}

function pnum(start, n, c) {
	start = P
	if (substr(T, P, 1) == "-")
		P++
	c = substr(T, P, 1)
	if (c == "0")
		P++
	else if (c >= "1" && c <= "9") {
		while (P <= TL && isdigit(substr(T, P, 1)))
			P++
	} else
		return perr("bad number")
	if (substr(T, P, 1) == ".") {
		P++
		if (!isdigit(substr(T, P, 1)))
			return perr("bad number")
		while (P <= TL && isdigit(substr(T, P, 1)))
			P++
	}
	c = substr(T, P, 1)
	if (c == "e" || c == "E") {
		P++
		c = substr(T, P, 1)
		if (c == "+" || c == "-")
			P++
		if (!isdigit(substr(T, P, 1)))
			return perr("bad number")
		while (P <= TL && isdigit(substr(T, P, 1)))
			P++
	}
	n = newnode("num")
	RAW0[n] = start
	RAW1[n] = P - 1
	RV[n] = substr(T, start, P - start)
	return n
}

function pstrnode(n, start) {
	start = P
	if (pstr() < 0)
		return -1
	n = newnode("str")
	RAW0[n] = start
	RAW1[n] = P - 1
	RV[n] = SR
	SVAL[n] = SV
	return n
}

function hex4(i, c, d, v) {
	v = 0
	for (i = 0; i < 4; i++) {
		c = substr(T, P + i, 1)
		d = index(HEXD, tolower(c))
		if (c == "" || d == 0)
			return -1
		v = v * 16 + d - 1
	}
	P += 4
	return v
}

function utf8(cp) {
	if (cp < 128)
		return CHR[cp]
	if (cp < 2048)
		return CHR[192 + int(cp / 64)] CHR[128 + cp % 64]
	if (cp < 65536)
		return CHR[224 + int(cp / 4096)] CHR[128 + int(cp / 64) % 64] CHR[128 + cp % 64]
	return CHR[240 + int(cp / 262144)] CHR[128 + int(cp / 4096) % 64] CHR[128 + int(cp / 64) % 64] CHR[128 + cp % 64]
}

# Length of the valid UTF-8 sequence that starts at byte p of s, or -1.
function u8len(s, p, b0, b1, lo, hi, n, i, b) {
	b0 = ORD[substr(s, p, 1)] + 0
	lo = 128
	hi = 191
	if (b0 >= 194 && b0 <= 223)
		n = 2
	else if (b0 == 224) {
		n = 3
		lo = 160
	} else if ((b0 >= 225 && b0 <= 236) || b0 == 238 || b0 == 239)
		n = 3
	else if (b0 == 237) {
		n = 3
		hi = 159
	} else if (b0 == 240) {
		n = 4
		lo = 144
	} else if (b0 >= 241 && b0 <= 243)
		n = 4
	else if (b0 == 244) {
		n = 4
		hi = 143
	} else
		return -1
	b1 = ORD[substr(s, p + 1, 1)] + 0
	if (b1 < lo || b1 > hi)
		return -1
	for (i = 2; i < n; i++) {
		b = ORD[substr(s, p + i, 1)] + 0
		if (b < 128 || b > 191)
			return -1
	}
	return n
}

# Parse the string token at P (on its opening quote). Sets SV (decoded) and SR (raw token).
function pstr(start, c, o, out, cp, cp2, n) {
	start = P
	P++
	out = ""
	while (1) {
		if (P > TL)
			return perr("unterminated string")
		c = substr(T, P, 1)
		if (c == "\"") {
			P++
			break
		}
		if (c == "\\") {
			P++
			c = substr(T, P, 1)
			if (c == "\"" || c == "\\" || c == "/") {
				out = out c
				P++
			} else if (c == "b") {
				out = out CHR[8]
				P++
			} else if (c == "f") {
				out = out CHR[12]
				P++
			} else if (c == "n") {
				out = out "\n"
				P++
			} else if (c == "r") {
				out = out CHR[13]
				P++
			} else if (c == "t") {
				out = out "\t"
				P++
			} else if (c == "u") {
				P++
				cp = hex4()
				if (cp < 0)
					return perr("bad \\u escape")
				if (cp >= 55296 && cp <= 56319) {
					if (substr(T, P, 2) != "\\u")
						return perr("lone surrogate escape")
					P += 2
					cp2 = hex4()
					if (cp2 < 56320 || cp2 > 57343)
						return perr("lone surrogate escape")
					cp = 65536 + (cp - 55296) * 1024 + (cp2 - 56320)
				} else if (cp >= 56320 && cp <= 57343)
					return perr("lone surrogate escape")
				if (cp == 0)
					return perr("\\u0000 in a string")
				out = out utf8(cp)
			} else
				return perr("bad escape")
			continue
		}
		o = ORD[c] + 0
		if (o < 32)
			return perr("control character in a string")
		if (o < 128) {
			out = out c
			P++
			continue
		}
		n = u8len(T, P)
		if (n < 0)
			return perr("invalid UTF-8")
		out = out substr(T, P, n)
		P += n
	}
	SV = out
	SR = substr(T, start, P - start)
	return 1
}

function pobj(n, c, k, kr, v, i) {
	if (++DEPTH > 64)
		return perr("nested too deeply")
	n = newnode("obj")
	RAW0[n] = P
	P++
	skipws()
	if (substr(T, P, 1) == "}") {
		P++
		RAW1[n] = P - 1
		DEPTH--
		return n
	}
	while (1) {
		skipws()
		if (substr(T, P, 1) != "\"")
			return perr("expected a key")
		if (pstr() < 0)
			return -1
		k = SV
		kr = SR
		for (i = 1; i <= CN[n]; i++)
			if (KV[n, i] == k)
				return perr("duplicate key")
		skipws()
		if (substr(T, P, 1) != ":")
			return perr("expected a colon")
		P++
		v = pval()
		if (v < 0)
			return -1
		i = ++CN[n]
		KV[n, i] = k
		KR[n, i] = kr
		CH[n, i] = v
		skipws()
		c = substr(T, P, 1)
		if (c == ",") {
			P++
			continue
		}
		if (c == "}") {
			P++
			break
		}
		return perr("expected a comma or }")
	}
	RAW1[n] = P - 1
	DEPTH--
	return n
}

function parr(n, c, v, i) {
	if (++DEPTH > 64)
		return perr("nested too deeply")
	n = newnode("arr")
	RAW0[n] = P
	P++
	skipws()
	if (substr(T, P, 1) == "]") {
		P++
		RAW1[n] = P - 1
		DEPTH--
		return n
	}
	while (1) {
		v = pval()
		if (v < 0)
			return -1
		i = ++CN[n]
		CH[n, i] = v
		skipws()
		c = substr(T, P, 1)
		if (c == ",") {
			P++
			continue
		}
		if (c == "]") {
			P++
			break
		}
		return perr("expected a comma or ]")
	}
	RAW1[n] = P - 1
	DEPTH--
	return n
}

# The value of node n without insignificant white space (escapes kept as written).
function compact(n, s, i) {
	if (TY[n] == "obj") {
		s = "{"
		for (i = 1; i <= CN[n]; i++)
			s = s (i > 1 ? "," : "") KR[n, i] ":" compact(CH[n, i])
		return s "}"
	}
	if (TY[n] == "arr") {
		s = "["
		for (i = 1; i <= CN[n]; i++)
			s = s (i > 1 ? "," : "") compact(CH[n, i])
		return s "]"
	}
	return RV[n]
}

# The child of object n under key k, or 0.
function member(n, k, i) {
	for (i = 1; i <= CN[n]; i++)
		if (KV[n, i] == k)
			return CH[n, i]
	return 0
}

function isws(c) {
	return c == " " || c == "\t" || c == "\n" || c == "\r" || c == CHR[11] || c == CHR[12]
}

function trim(s, a, b) {
	a = 1
	b = length(s)
	while (a <= b && isws(substr(s, a, 1)))
		a++
	while (b >= a && isws(substr(s, b, 1)))
		b--
	return substr(s, a, b - a + 1)
}

# ---------------------------------------------------------------------------------------------
# Install manifest: form detection and entries (the same rules as the Rust readers).
# Sets FORM, NE, EN[1..NE] (entry nodes), TOP (the object for FORM "object"), DOCT (the text the
# nodes point into, for FORM array/object). Returns 1, or 0 with MERR set.
# ---------------------------------------------------------------------------------------------

function read_manifest(text, t, n, e, i, nl, line, k, cnt) {
	MERR = ""
	NE = 0
	t = trim(text)
	if (t == "") {
		FORM = "array"
		return 1
	}
	n = parse_doc(t)
	if (n > 0) {
		DOCT = t
		if (TY[n] == "arr") {
			FORM = "array"
			for (i = 1; i <= CN[n]; i++)
				EN[++NE] = CH[n, i]
			return check_entries()
		}
		if (TY[n] == "obj") {
			e = member(n, "entries")
			if (e > 0) {
				if (TY[e] != "arr") {
					MERR = "\"entries\" is not an array"
					return 0
				}
				FORM = "object"
				TOP = n
				for (i = 1; i <= CN[e]; i++)
					EN[++NE] = CH[e, i]
				return check_entries()
			}
			FORM = "lines"
			EN[++NE] = n
			return check_entries()
		}
		MERR = "the manifest is not an array or an object"
		return 0
	}
	# Not one JSON value: one object per line.
	FORM = "lines"
	cnt = split(t, LN, "\n")
	for (k = 1; k <= cnt; k++) {
		line = LN[k]
		if (substr(line, length(line), 1) == CHR[13])
			line = substr(line, 1, length(line) - 1)
		if (trim(line) == "")
			continue
		n = parse_doc(line)
		if (n < 0) {
			MERR = "line " k ": " ERR
			return 0
		}
		if (TY[n] != "obj") {
			MERR = "line " k ": not an object"
			return 0
		}
		EN[++NE] = n
	}
	return check_entries()
}

# Classify each entry: EK[i] = path|file|dir|shortcut|unknown, EP[i] = path, ES[i] = appid.
function check_entries(i, n, j, k, npk, v, s) {
	for (i = 1; i <= NE; i++) {
		n = EN[i]
		if (TY[n] != "obj") {
			MERR = "entry " i " is not an object"
			return 0
		}
		npk = 0
		EK[i] = "unknown"
		EP[i] = ""
		ES[i] = ""
		EX[i] = ""
		EH[i] = ""
		s = 0
		for (j = 1; j <= CN[n]; j++) {
			k = KV[n, j]
			v = CH[n, j]
			if (k == "path" || k == "file" || k == "dir") {
				npk++
				if (TY[v] != "str") {
					MERR = "entry " i ": \"" k "\" is not a string"
					return 0
				}
				EK[i] = k
				EP[i] = SVAL[v]
			} else if (k == "removeIf") {
				if (TY[v] != "str") {
					MERR = "entry " i ": \"removeIf\" is not a string"
					return 0
				}
				EX[i] = SVAL[v]
			} else if (k == "sha256") {
				if (TY[v] != "str") {
					MERR = "entry " i ": \"sha256\" is not a string"
					return 0
				}
				EH[i] = SVAL[v]
			} else if (k == "shortcut") {
				s = 1
				if (TY[v] != "num" || RV[v] !~ /^[0-9]+$/ || length(RV[v]) > 10 || (length(RV[v]) == 10 && RV[v] > "4294967295")) {
					MERR = "entry " i ": the shortcut is not an app id"
					return 0
				}
				ES[i] = RV[v]
			}
		}
		if (npk > 1) {
			MERR = "entry " i " has more than one path"
			return 0
		}
		if (npk == 1 && s) {
			MERR = "entry " i " has both a path and a shortcut"
			return 0
		}
		if (npk == 1 && EP[i] == "") {
			MERR = "entry " i " has an empty path"
			return 0
		}
		if (s)
			EK[i] = "shortcut"
	}
	return 1
}

# A string as one shell word in single quotes.
function shq(s, out, i) {
	out = "'"
	while ((i = index(s, "'")) > 0) {
		out = out substr(s, 1, i - 1) "'\\''"
		s = substr(s, i + 1)
	}
	return out s "'"
}

# A path for messages: ~ for the home folder, every control character (C0, DEL, C1) and every
# byte that is not valid UTF-8 shown as "?".
function display(s, home, out, i, n, c, o, l) {
	if (home != "" && s == home)
		return "~"
	if (home != "" && substr(s, 1, length(home) + 1) == home "/")
		s = "~" substr(s, length(home) + 1)
	out = ""
	n = length(s)
	i = 1
	while (i <= n) {
		c = substr(s, i, 1)
		o = ORD[c] + 0
		if (o < 32 || o == 127) {
			out = out "?"
			i++
		} else if (o < 128) {
			out = out c
			i++
		} else {
			l = u8len(s, i)
			if (l < 0) {
				out = out "?"
				i++
			} else if (l == 2 && o == 194 && ORD[substr(s, i + 1, 1)] < 160) {
				out = out "?"
				i += 2
			} else {
				out = out substr(s, i, l)
				i += l
			}
		}
	}
	return out
}

function do_manifest(i, home) {
	if (!read_manifest(IN)) {
		printf "%s\n", MERR > "/dev/stderr"
		return 1
	}
	home = ENVIRON["HOME"]
	printf "M_FORM=%s\nM_N=%d\n", FORM, NE
	for (i = 1; i <= NE; i++) {
		printf "M_K%d=%s\nM_X%d=%s\nM_H%d=%s\n", i, EK[i], i, shq(EX[i]), i, shq(EH[i])
		if (EK[i] == "shortcut")
			printf "M_S%d=%s\n", i, ES[i]
		else if (EK[i] != "unknown")
			printf "M_P%d=%s\nM_D%d=%s\n", i, shq(EP[i]), i, shq(display(EP[i], home))
		else
			printf "M_D%d=%s\n", i, shq(display(compact(EN[i]), ""))
	}
	return 0
}

# ---------------------------------------------------------------------------------------------
# Writing. New entries look like serde_json's output (pretty for the array and object forms,
# compact for the line form); existing entries are copied as written (the line form gets them
# without line breaks).
# ---------------------------------------------------------------------------------------------

# A JSON string token, escaped the way serde_json does.
function jstr(s, out, i, n, c, o) {
	out = "\""
	n = length(s)
	for (i = 1; i <= n; i++) {
		c = substr(s, i, 1)
		o = ORD[c] + 0
		if (c == "\"")
			out = out "\\\""
		else if (c == "\\")
			out = out "\\\\"
		else if (o >= 32)
			out = out c
		else if (o == 8)
			out = out "\\b"
		else if (o == 9)
			out = out "\\t"
		else if (o == 10)
			out = out "\\n"
		else if (o == 12)
			out = out "\\f"
		else if (o == 13)
			out = out "\\r"
		else
			out = out "\\u00" substr(HEXD, int(o / 16) + 1, 1) substr(HEXD, o % 16 + 1, 1)
	}
	return out "\""
}

# Valid UTF-8 without control characters?
function clean_utf8(s, i, n, o, l) {
	n = length(s)
	i = 1
	while (i <= n) {
		o = ORD[substr(s, i, 1)] + 0
		if (o < 32 || o == 127)
			return 0
		if (o < 128) {
			i++
			continue
		}
		l = u8len(s, i)
		if (l < 0)
			return 0
		i += l
	}
	return 1
}

function new_entry(key, path, indent) {
	if (key == "vdf") {
		if (FORM == "lines")
			return "{\"file\":" jstr(path) ",\"removeIf\":\"empty-steam-shortcuts\"}"
		return "{\n" indent "  \"file\": " jstr(path) ",\n" indent "  \"removeIf\": \"empty-steam-shortcuts\"\n" indent "}"
	}
	if (FORM == "lines")
		return "{" jstr(key) ":" jstr(path) "}"
	return "{\n" indent "  " jstr(key) ": " jstr(path) "\n" indent "}"
}

function do_write(i, j, cnt, nadd, ndel, line, tab, key, path, have, out, indent, items, ni, t, e) {
	if (!read_manifest(IN)) {
		printf "%s\n", MERR > "/dev/stderr"
		return 1
	}
	ndel = split(ENVIRON["BATHYS_M_DEL"], DEL, "\n")
	for (i = 1; i <= ndel; i++)
		if (DEL[i] != "")
			DROP[DEL[i]] = 1
	indent = (FORM == "object") ? "    " : "  "
	ni = 0
	for (i = 1; i <= NE; i++) {
		if (EK[i] != "shortcut" && EK[i] != "unknown") {
			if (EP[i] in DROP)
				continue
			HAVE[EP[i]] = 1
		}
		e = EN[i]
		if (FORM == "lines")
			ITEM[++ni] = compact(e)
		else
			ITEM[++ni] = substr(DOCT, RAW0[e], RAW1[e] - RAW0[e] + 1)
	}
	nadd = split(ENVIRON["BATHYS_M_ADD"], ADD, "\n")
	for (i = 1; i <= nadd; i++) {
		line = ADD[i]
		if (line == "")
			continue
		tab = index(line, "\t")
		key = substr(line, 1, tab - 1)
		path = substr(line, tab + 1)
		if (tab < 2 || (key != "file" && key != "dir" && key != "vdf") || substr(path, 1, 1) != "/" || !clean_utf8(path)) {
			printf "cannot record this path: %s\n", display(path, "") > "/dev/stderr"
			return 1
		}
		if (path in HAVE)
			continue
		HAVE[path] = 1
		ITEM[++ni] = new_entry(key, path, indent)
	}
	if (FORM == "lines") {
		for (i = 1; i <= ni; i++)
			printf "%s\n", ITEM[i]
		return 0
	}
	items = ""
	for (i = 1; i <= ni; i++)
		items = items (i > 1 ? ",\n" : "") indent ITEM[i]
	if (FORM == "array") {
		if (ni == 0)
			printf "[]\n"
		else
			printf "[\n%s\n]\n", items
		return 0
	}
	out = "{\n"
	for (j = 1; j <= CN[TOP]; j++) {
		out = out (j > 1 ? ",\n" : "") "  " KR[TOP, j] ": "
		if (KV[TOP, j] == "entries")
			out = out (ni == 0 ? "[]" : "[\n" items "\n  ]")
		else {
			t = CH[TOP, j]
			out = out substr(DOCT, RAW0[t], RAW1[t] - RAW0[t] + 1)
		}
	}
	printf "%s\n}\n", out
	return 0
}

# ---------------------------------------------------------------------------------------------
# Other files.
# ---------------------------------------------------------------------------------------------

# hostd's data/plugin-data/<id>/artwork-backup/ledger.json: {"version":1,"entries":[...]}.
function do_ledger(n, e) {
	n = parse_doc(trim(IN))
	if (n < 0 || TY[n] != "obj") {
		print "error"
		return 0
	}
	e = member(n, "entries")
	if (e == 0) {
		print 0
		return 0
	}
	if (TY[e] != "arr") {
		print "error"
		return 0
	}
	print CN[e]
	return 0
}

# hostd's state/steam/debug-flag.json: {"created": ["<path>", ...]}.
function do_flagrecord(n, c, i, k, v, home) {
	home = ENVIRON["HOME"]
	n = parse_doc(trim(IN))
	if (n < 0 || TY[n] != "obj") {
		print "F_N=0"
		return 1
	}
	c = member(n, "created")
	if (c == 0 || TY[c] != "arr") {
		print "F_N=0"
		return 0
	}
	k = 0
	for (i = 1; i <= CN[c]; i++) {
		v = CH[c, i]
		if (TY[v] != "str" || SVAL[v] == "")
			continue
		k++
		printf "F_P%d=%s\nF_D%d=%s\n", k, shq(SVAL[v]), k, shq(display(SVAL[v], home))
	}
	printf "F_N=%d\n", k
	return 0
}

# PAYLOAD.sha256: "<64 lowercase hex>  <relative path>" per line (sha256sum's text form).
function do_payload(cnt, i, line, h, path, nseg, j) {
	cnt = split(IN, LN, "\n")
	if (IN == "") {
		print "PAYLOAD.sha256 is empty" > "/dev/stderr"
		return 1
	}
	for (i = 1; i <= cnt; i++) {
		line = LN[i]
		h = substr(line, 1, 64)
		path = substr(line, 67)
		if (length(h) != 64 || h !~ /^[0-9a-f]+$/ || substr(line, 65, 2) != "  " || path == "") {
			printf "PAYLOAD.sha256 line %d is not in sha256sum format\n", i > "/dev/stderr"
			return 1
		}
		if (!clean_utf8(path) || substr(path, 1, 1) == "/" || substr(path, 1, 1) == "\\") {
			printf "PAYLOAD.sha256 line %d names a bad path\n", i > "/dev/stderr"
			return 1
		}
		nseg = split(path, SEG, "/")
		for (j = 1; j <= nseg; j++)
			if (SEG[j] == "" || SEG[j] == "." || SEG[j] == "..") {
				printf "PAYLOAD.sha256 line %d names a bad path\n", i > "/dev/stderr"
				return 1
			}
		if (path in SEEN) {
			printf "PAYLOAD.sha256 lists %s twice\n", path > "/dev/stderr"
			return 1
		}
		SEEN[path] = 1
		printf "%s\n", path
	}
	return 0
}

function do_utf8(cnt, i) {
	cnt = split(ENVIRON["BATHYS_M_CHECK"], LN, "\n")
	for (i = 1; i <= cnt; i++)
		if (!clean_utf8(LN[i])) {
			printf "%s\n", display(LN[i], "")
			return 1
		}
	print "ok"
	return 0
}

# JSON string for text that may not be valid UTF-8 (invalid bytes become U+FFFD).
function jtext(s, out, i, n, c, o, l) {
	out = ""
	n = length(s)
	i = 1
	while (i <= n) {
		c = substr(s, i, 1)
		o = ORD[c] + 0
		if (o < 128) {
			out = out c
			i++
			continue
		}
		l = u8len(s, i)
		if (l < 0) {
			out = out utf8(65533)
			i++
		} else {
			out = out substr(s, i, l)
			i += l
		}
	}
	return jstr(out)
}

function jlist(name, cnt, arr, s, i) {
	s = "  " jstr(name) ": ["
	for (i = 1; i <= cnt; i++)
		s = s (i > 1 ? ", " : "") jtext(arr[i])
	return s "]"
}

function do_report(cnt, i, f, n, line, st, nf, nk, nw, s) {
	cnt = (IN == "") ? 0 : split(IN, LN, "\n")
	n = 0
	nf = 0
	nk = 0
	nw = 0
	s = ""
	for (i = 1; i <= cnt; i++) {
		line = LN[i]
		if (line == "")
			continue
		split(line, f, "\t")
		st = f[1]
		n++
		s = s (n > 1 ? ",\n" : "") "    {\"id\": " jtext(f[2]) ", \"status\": " jtext(st) ", \"path\": " jtext(f[3]) ", \"message\": " jtext(f[4]) "}"
		if (st == "fail")
			LEFT[++nf] = f[3]
		else if (st == "kept")
			KEPT[++nk] = f[3]
		else if (st == "warn")
			WARN[++nw] = f[4]
	}
	printf "{\n"
	printf "  \"schema\": \"bathys-verify-clean/1\",\n"
	printf "  \"version\": %s,\n", jtext(ENVIRON["BATHYS_VC_VERSION"])
	if (ENVIRON["BATHYS_VC_ERROR"] != "") {
		# The checks could not run (bathys-verify-clean exits 3).
		printf "  \"checked\": false,\n  \"error\": %s,\n  \"clean\": false,\n", jtext(ENVIRON["BATHYS_VC_ERROR"])
	} else
		printf "  \"checked\": true,\n  \"clean\": %s,\n", (nf == 0 ? "true" : "false")
	printf "  \"strict\": %s,\n", (ENVIRON["BATHYS_VC_STRICT"] == "1" ? "true" : "false")
	printf "  \"manifest\": %s,\n", jtext(ENVIRON["BATHYS_VC_MANIFEST"])
	printf "%s,\n%s,\n%s,\n", jlist("left", nf, LEFT), jlist("kept", nk, KEPT), jlist("warnings", nw, WARN)
	printf "  \"results\": [%s%s%s]\n}\n", (n ? "\n" : ""), s, (n ? "\n  " : "")
	return 0
}

# ---------------------------------------------------------------------------------------------
# `systemctl --user show-environment`: one KEY=value per line. A value that needs quoting is
# written $'...' (systemd's shell_maybe_quote with SHELL_ESCAPE_POSIX): \\ and \' for a backslash
# and a quote, \a \b \f \n \r \t \v and \NNN (octal) for control characters and bytes that are not
# UTF-8. Only the variables the installer compares are printed, as BS_SDE_<name>=<shell word>.
# A $'...' value that does not decode is printed as written (it then matches nothing).
# ---------------------------------------------------------------------------------------------

function sd_unquote(v, n, i, c, d, out, k, o) {
	n = length(v)
	if (n < 3 || substr(v, 1, 2) != "$'" || substr(v, n, 1) != "'")
		return v
	out = ""
	i = 3
	while (i < n) {
		c = substr(v, i, 1)
		if (c == "'")
			return v
		if (c != "\\") {
			out = out c
			i++
			continue
		}
		if (i + 1 >= n)
			return v
		d = substr(v, i + 1, 1)
		i += 2
		if (d == "a") out = out CHR[7]
		else if (d == "b") out = out CHR[8]
		else if (d == "f") out = out CHR[12]
		else if (d == "n") out = out "\n"
		else if (d == "r") out = out CHR[13]
		else if (d == "t") out = out "\t"
		else if (d == "v") out = out CHR[11]
		else if (d == "\\" || d == "'" || d == "\"" || d == "?") out = out d
		else if (d ~ /^[0-7]$/) {
			o = d + 0
			for (k = 0; k < 2 && i < n && substr(v, i, 1) ~ /^[0-7]$/; k++) {
				o = o * 8 + substr(v, i, 1)
				i++
			}
			if (o < 1 || o > 255)
				return v
			out = out CHR[o]
		} else
			return v
	}
	return out
}

function do_sdenv(cnt, i, line, eq, k) {
	split("HOME BATHYS_PREFIX BATHYS_HOME XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME XDG_RUNTIME_DIR", WK, " ")
	for (i in WK)
		WANT[WK[i]] = 1
	cnt = split(IN, LN, "\n")
	for (i = 1; i <= cnt; i++) {
		line = LN[i]
		eq = index(line, "=")
		if (eq < 2)
			continue
		k = substr(line, 1, eq - 1)
		if (!(k in WANT))
			continue
		printf "BS_SDE_%s=%s\n", k, shq(sd_unquote(substr(line, eq + 1)))
	}
	return 0
}
