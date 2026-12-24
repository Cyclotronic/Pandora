# Datron / Wavetek 1281 IEEE-488.2 Communication Reference

Remote programming summary for the Datron / Wavetek Model 1281 over GPIB (IEEE-488.2).

---

## 1. Identity, Options & Status

| Query / Command | Purpose |
| :--- | :--- |
| `*IDN?` | Returns manufacturer, model (`1281`), serial, and firmware revision. |
| `*OPT?` | Reports installed hardware options (`10`=ACV, `20`=Ohms, `30`=Current, `40`=Rear/Ratio). |
| `ERR?` | Reads and pops the next error from the error queue (`0,"No error"` when empty). |
| `*CLS` | Clears status registers and error queue. |
| `*TST?` | Executes internal self-test (`0` = pass). |

---

## 2. Configuration & Triggering

```text
INPUT FRONT
DCV 10,RESL8,FAST_OFF,FILT_ON,INT_GRD
X?
```

### High-Resolution ACV Example
```text
INPUT FRONT
ACV 10,RESL6,FAST_OFF,ACCP,FILT40,INT_GRD
X?
```

### Rear Dual-Channel Ratio Example
```text
INPUT DIV_B
DCV 10,RESL8,FAST_OFF,FILT_ON,INT_GRD
X?
```
