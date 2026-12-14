# C0 controls inside escape sequences

A C0 control byte can arrive in the middle of an escape sequence; the terminal acts on it
and carries on with the sequence.
