# Protocol of the Monitor application

The Monitor screen shows the state of a PC: CPU, RAM and disk C. The data comes from AIDA64 on the PC. AIDA64 must have the "RemoteSensor LCD" feature on, with its HTTP server on TCP port 80.

Sources:

- the GeekMagic PDF "How to use Monitor APP"
- the GeekMagic file `monitor_config_file_v1.2.rslcd` (the AIDA64 LCD items)

## Request

At each refresh, the device does these steps:

1. It reads the address of the PC from its settings: `<ip>` or `<ip>:<port>`. The default port is 80.
2. It opens a TCP connection to the PC.
3. It sends this HTTP request:

   ```http
   GET /sse HTTP/1.1
   Content-Type:application/json;charset=utf-8
   Host: <ip>
   User-Agent:Smalltv-Pro
   Connection: close

   ```

4. It reads the body of the response, then it looks for the labels in the data.

AIDA64 sends Server-Sent Events, for example `data: Page0|{|}Simple1|F_CPU: 3192 MHz{|}...`. Record a real response of AIDA64 to confirm the format.

## Values

For each label, the device takes the text between the label and the unit, then converts it to a number:

| Label | Unit (end of the value) | Meaning | Type |
|-------|-------------------------|---------|------|
| `F_CPU:` | `MHz` | CPU clock | integer |
| `UP_CPU:` | `%` | CPU usage | integer |
| `UP_RAM:` | `%` | RAM usage | integer |
| `T_CPU:` | `℃` (U+2103) | CPU temperature | integer |
| `PW_CPU:` | `W` | CPU power | float |
| `UP_DRIVE_C:` | `%` | used space of the disk C | integer |
| `FR_DRIVE_C:` | `GB` | free space of the disk C | integer |
| `U_DRIVE_C:` | `GB` | used space of the disk C | integer |
| `TIME:` | `{` | time of the PC | text |

The labels are the labels of the AIDA64 LCD items in `monitor_config_file_v1.2.rslcd`. The user can change them in AIDA64. If a label changes, the device does not find the value.

## Notes for the new firmware

- The protocol needs no change on the PC: keep the same request and the same labels, so the user keeps the same AIDA64 configuration.
- Read the full SSE line, and parse all the `{|}` fields.
- Keep 2 settings: the address of the PC (with an optional port) and the refresh interval, in seconds.
- Keep a fixed-size ring buffer for the history of the CPU usage (the curve of the screen).
