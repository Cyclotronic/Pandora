//! HP / Agilent / Keysight 3458A calibration constants reference table (constants 1..=253)
//! and diagnostic lookup helpers for `CAL VALUE OUT OF RANGE <id>` / `TEST VALUE OUT OF RANGE <id>`
//! error reporting.
//!
//! Descriptions and calibration sources follow the published Keysight 3458A Calibration Manual
//! (`03458-90017`, Chapter 5 `CAL?` table) and Assembly-Level Repair Manual (`03458-90011`,
//! Chapter 4 assembly-level troubleshooting).

/// Metadata for one HP / Agilent / Keysight 3458A internal calibration constant (`CAL? 1..=253`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hp3458aCalConstantInfo {
    /// Constant identifier (`1..=253`).
    pub id: u16,
    /// Official constant description / affected range.
    pub name: &'static str,
    /// Calibration or autocalibration routine that derives this constant.
    pub derived_from: &'static str,
    /// Probable hardware assembly(s) implicated when this constant is out of range.
    pub probable_assembly: &'static str,
}

const A1_DC: &str = "A1 (DC Circuitry)";
const A2_AC: &str = "A2 (AC Converter)";
const A3_AD: &str = "A3 (A/D Converter & Inguard Logic)";
const A1_OR_A3: &str = "A1 (DC Circuitry) or A3 (A/D Converter & Inguard Logic)";
const A2_OR_A1: &str = "A2 (AC Converter) or A1 (DC Circuitry)";
const A2_OR_A3: &str = "A2 (AC Converter) or A3 (A/D Converter & Inguard Logic)";
const A1_OR_A5: &str = "A1 (DC Circuitry) or A5 (CalRAM / NVRAM)";
const A9_OR_A1_A5: &str = "A9 (DC Reference), A1 (DC Circuitry), or A5 (CalRAM / NVRAM)";

const SRC_EXT_GAIN: &str = "External gain adjustment (CAL)";
const SRC_EXT_ZERO: &str = "External zero adjustment (CAL 0)";
const SRC_CAL_TEMP: &str = "Internal temperature at last CAL";
const SRC_ACAL_DCV: &str = "ACAL DCV";
const SRC_ACAL_OHMS: &str = "ACAL OHMS";
const SRC_ACAL_AC: &str = "ACAL AC";
const SRC_SCAL: &str = "SCAL";

const fn c(
    id: u16,
    name: &'static str,
    derived_from: &'static str,
    probable_assembly: &'static str,
) -> Hp3458aCalConstantInfo {
    Hp3458aCalConstantInfo {
        id,
        name,
        derived_from,
        probable_assembly,
    }
}

/// Complete 253-entry HP / Agilent / Keysight 3458A calibration constants table (`CAL? 1..=253`).
pub const HP3458A_CAL_CONSTANTS: [Hp3458aCalConstantInfo; 253] = [
    c(1, "40 kΩ Reference", SRC_EXT_GAIN, A1_OR_A5),
    c(2, "7 V Reference", SRC_EXT_GAIN, A9_OR_A1_A5),
    c(3, "DCV zero front 100 mV", SRC_EXT_ZERO, A1_DC),
    c(4, "DCV zero rear 100 mV", SRC_EXT_ZERO, A1_DC),
    c(5, "DCV zero front 1 V", SRC_EXT_ZERO, A1_DC),
    c(6, "DCV zero rear 1 V", SRC_EXT_ZERO, A1_DC),
    c(7, "DCV zero front 10 V", SRC_EXT_ZERO, A1_DC),
    c(8, "DCV zero rear 10 V", SRC_EXT_ZERO, A1_DC),
    c(9, "DCV zero front 100 V", SRC_EXT_ZERO, A1_DC),
    c(10, "DCV zero rear 100 V", SRC_EXT_ZERO, A1_DC),
    c(11, "DCV zero front 1 kV", SRC_EXT_ZERO, A1_DC),
    c(12, "DCV zero rear 1 kV", SRC_EXT_ZERO, A1_DC),
    c(13, "OHM 2W zero front 10 Ω", SRC_EXT_ZERO, A1_DC),
    c(14, "OHM 2W zero front 100 Ω", SRC_EXT_ZERO, A1_DC),
    c(15, "OHM 2W zero front 1 kΩ", SRC_EXT_ZERO, A1_DC),
    c(16, "OHM 2W zero front 10 kΩ", SRC_EXT_ZERO, A1_DC),
    c(17, "OHM 2W zero front 100 kΩ", SRC_EXT_ZERO, A1_DC),
    c(18, "OHM 2W zero front 1 MΩ", SRC_EXT_ZERO, A1_DC),
    c(19, "OHM 2W zero front 10 MΩ", SRC_EXT_ZERO, A1_DC),
    c(20, "OHM 2W zero front 100 MΩ", SRC_EXT_ZERO, A1_DC),
    c(21, "OHM 2W zero front 1 GΩ", SRC_EXT_ZERO, A1_DC),
    c(22, "OHM 2W zero rear 10 Ω", SRC_EXT_ZERO, A1_DC),
    c(23, "OHM 2W zero rear 100 Ω", SRC_EXT_ZERO, A1_DC),
    c(24, "OHM 2W zero rear 1 kΩ", SRC_EXT_ZERO, A1_DC),
    c(25, "OHM 2W zero rear 10 kΩ", SRC_EXT_ZERO, A1_DC),
    c(26, "OHM 2W zero rear 100 kΩ", SRC_EXT_ZERO, A1_DC),
    c(27, "OHM 2W zero rear 1 MΩ", SRC_EXT_ZERO, A1_DC),
    c(28, "OHM 2W zero rear 10 MΩ", SRC_EXT_ZERO, A1_DC),
    c(29, "OHM 2W zero rear 100 MΩ", SRC_EXT_ZERO, A1_DC),
    c(30, "OHM 2W zero rear 1 GΩ", SRC_EXT_ZERO, A1_DC),
    c(31, "OHMF 4W zero front 10 Ω", SRC_EXT_ZERO, A1_DC),
    c(32, "OHMF 4W zero front 100 Ω", SRC_EXT_ZERO, A1_DC),
    c(33, "OHMF 4W zero front 1 kΩ", SRC_EXT_ZERO, A1_DC),
    c(34, "OHMF 4W zero front 10 kΩ", SRC_EXT_ZERO, A1_DC),
    c(35, "OHMF 4W zero front 100 kΩ", SRC_EXT_ZERO, A1_DC),
    c(36, "OHMF 4W zero front 1 MΩ", SRC_EXT_ZERO, A1_DC),
    c(37, "OHMF 4W zero front 10 MΩ", SRC_EXT_ZERO, A1_DC),
    c(38, "OHMF 4W zero front 100 MΩ", SRC_EXT_ZERO, A1_DC),
    c(39, "OHMF 4W zero front 1 GΩ", SRC_EXT_ZERO, A1_DC),
    c(40, "OHMF 4W zero rear 10 Ω", SRC_EXT_ZERO, A1_DC),
    c(41, "OHMF 4W zero rear 100 Ω", SRC_EXT_ZERO, A1_DC),
    c(42, "OHMF 4W zero rear 1 kΩ", SRC_EXT_ZERO, A1_DC),
    c(43, "OHMF 4W zero rear 10 kΩ", SRC_EXT_ZERO, A1_DC),
    c(44, "OHMF 4W zero rear 100 kΩ", SRC_EXT_ZERO, A1_DC),
    c(45, "OHMF 4W zero rear 1 MΩ", SRC_EXT_ZERO, A1_DC),
    c(46, "OHMF 4W zero rear 10 MΩ", SRC_EXT_ZERO, A1_DC),
    c(47, "OHMF 4W zero rear 100 MΩ", SRC_EXT_ZERO, A1_DC),
    c(48, "OHMF 4W zero rear 1 GΩ", SRC_EXT_ZERO, A1_DC),
    c(49, "Offset OHM 10 Ω", SRC_EXT_ZERO, A1_DC),
    c(50, "Offset OHM 100 Ω", SRC_EXT_ZERO, A1_DC),
    c(51, "Offset OHM 1 kΩ", SRC_EXT_ZERO, A1_DC),
    c(52, "Offset OHM 10 kΩ", SRC_EXT_ZERO, A1_DC),
    c(53, "Offset OHM 100 kΩ", SRC_EXT_ZERO, A1_DC),
    c(54, "Offset OHM 1 MΩ", SRC_EXT_ZERO, A1_DC),
    c(55, "Offset OHM 10 MΩ", SRC_EXT_ZERO, A1_DC),
    c(56, "Offset OHM 100 MΩ", SRC_EXT_ZERO, A1_DC),
    c(57, "Offset OHM 1 GΩ", SRC_EXT_ZERO, A1_DC),
    c(58, "CAL 0 temperature", SRC_CAL_TEMP, A1_OR_A3),
    c(59, "CAL 10 V temperature", SRC_CAL_TEMP, A1_OR_A3),
    c(60, "CAL 10 kΩ temperature", SRC_CAL_TEMP, A1_OR_A3),
    c(61, "VOS DAC (bootstrap amp zero)", SRC_EXT_ZERO, A1_DC),
    c(62, "DCI zero rear 100 nA", SRC_ACAL_OHMS, A1_DC),
    c(63, "DCI zero rear 1 µA", SRC_ACAL_OHMS, A1_DC),
    c(64, "DCI zero rear 10 µA", SRC_ACAL_OHMS, A1_DC),
    c(65, "DCI zero rear 100 µA", SRC_ACAL_OHMS, A1_DC),
    c(66, "DCI zero rear 1 mA", SRC_ACAL_OHMS, A1_DC),
    c(67, "DCI zero rear 10 mA", SRC_ACAL_OHMS, A1_DC),
    c(68, "DCI zero rear 100 mA", SRC_ACAL_OHMS, A1_DC),
    c(69, "DCI zero rear 1 A", SRC_ACAL_OHMS, A1_DC),
    c(70, "DCV gain 100 mV", SRC_ACAL_DCV, A1_OR_A3),
    c(71, "DCV gain 1 V", SRC_ACAL_DCV, A1_OR_A3),
    c(72, "DCV gain 10 V", SRC_ACAL_DCV, A1_OR_A3),
    c(73, "DCV gain 100 V", SRC_ACAL_DCV, A1_DC),
    c(74, "DCV gain 1 kV", SRC_ACAL_DCV, A1_DC),
    c(75, "OHM gain 10 Ω", SRC_ACAL_OHMS, A1_DC),
    c(76, "OHM gain 100 Ω", SRC_ACAL_OHMS, A1_DC),
    c(77, "OHM gain 1 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(78, "OHM gain 10 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(79, "OHM gain 100 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(80, "OHM gain 1 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(81, "OHM gain 10 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(82, "OHM gain 100 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(83, "OHM gain 1 GΩ", SRC_ACAL_OHMS, A1_DC),
    c(84, "OHM OCOMP gain 10 Ω", SRC_ACAL_OHMS, A1_DC),
    c(85, "OHM OCOMP gain 100 Ω", SRC_ACAL_OHMS, A1_DC),
    c(86, "OHM OCOMP gain 1 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(87, "OHM OCOMP gain 10 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(88, "OHM OCOMP gain 100 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(89, "OHM OCOMP gain 1 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(90, "OHM OCOMP gain 10 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(91, "OHM OCOMP gain 100 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(92, "OHM OCOMP gain 1 GΩ", SRC_ACAL_OHMS, A1_DC),
    c(93, "DCI gain 100 nA", SRC_ACAL_OHMS, A1_DC),
    c(94, "DCI gain 1 µA", SRC_ACAL_OHMS, A1_DC),
    c(95, "DCI gain 10 µA", SRC_ACAL_OHMS, A1_DC),
    c(96, "DCI gain 100 µA", SRC_ACAL_OHMS, A1_DC),
    c(97, "DCI gain 1 mA", SRC_ACAL_OHMS, A1_DC),
    c(98, "DCI gain 10 mA", SRC_ACAL_OHMS, A1_DC),
    c(99, "DCI gain 100 mA", SRC_ACAL_OHMS, A1_DC),
    c(100, "DCI gain 1 A", SRC_ACAL_OHMS, A1_DC),
    c(101, "Precharge DAC", SRC_ACAL_OHMS, A1_DC),
    c(
        102,
        "MC DAC (input FET charge coupling)",
        SRC_ACAL_OHMS,
        A2_AC,
    ),
    c(103, "High-speed gain", SRC_ACAL_OHMS, A1_OR_A3),
    c(
        104,
        "IL (OHM current-source OFF leakage)",
        SRC_ACAL_OHMS,
        A1_DC,
    ),
    c(
        105,
        "IL2 (input leakage correction >= 1 MΩ)",
        SRC_ACAL_OHMS,
        A1_DC,
    ),
    c(106, "RIN (10 MΩ attenuator RP7)", SRC_ACAL_OHMS, A1_DC),
    c(107, "Low aperture", SRC_ACAL_DCV, A1_OR_A3),
    c(108, "High aperture", SRC_ACAL_DCV, A1_OR_A3),
    c(109, "High aperture slope 0.01 PLC", SRC_ACAL_DCV, A1_OR_A3),
    c(110, "High aperture slope 0.1 PLC", SRC_ACAL_DCV, A1_OR_A3),
    c(111, "High aperture null 0.01 PLC", SRC_ACAL_DCV, A1_OR_A3),
    c(112, "High aperture null 0.1 PLC", SRC_ACAL_DCV, A1_OR_A3),
    c(113, "Underload DCV 100 mV", SRC_ACAL_DCV, A1_DC),
    c(114, "Underload DCV 1 V", SRC_ACAL_DCV, A1_DC),
    c(115, "Underload DCV 10 V", SRC_ACAL_DCV, A1_DC),
    c(116, "Underload DCV 100 V", SRC_ACAL_DCV, A1_DC),
    c(117, "Underload DCV 1000 V", SRC_ACAL_DCV, A1_DC),
    c(118, "Overload DCV 100 mV", SRC_ACAL_DCV, A1_DC),
    c(119, "Overload DCV 1 V", SRC_ACAL_DCV, A1_DC),
    c(120, "Overload DCV 10 V", SRC_ACAL_DCV, A1_DC),
    c(121, "Overload DCV 100 V", SRC_ACAL_DCV, A1_DC),
    c(122, "Overload DCV 1000 V", SRC_ACAL_DCV, A1_DC),
    c(123, "Underload OHM 10 Ω", SRC_ACAL_OHMS, A1_DC),
    c(124, "Underload OHM 100 Ω", SRC_ACAL_OHMS, A1_DC),
    c(125, "Underload OHM 1 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(126, "Underload OHM 10 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(127, "Underload OHM 100 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(128, "Underload OHM 1 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(129, "Underload OHM 10 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(130, "Underload OHM 100 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(131, "Underload OHM 1 GΩ", SRC_ACAL_OHMS, A1_DC),
    c(132, "Overload OHM 10 Ω", SRC_ACAL_OHMS, A1_DC),
    c(133, "Overload OHM 100 Ω", SRC_ACAL_OHMS, A1_DC),
    c(134, "Overload OHM 1 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(135, "Overload OHM 10 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(136, "Overload OHM 100 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(137, "Overload OHM 1 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(138, "Overload OHM 10 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(139, "Overload OHM 100 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(140, "Overload OHM 1 GΩ", SRC_ACAL_OHMS, A1_DC),
    c(141, "Underload OHM OCOMP 10 Ω", SRC_ACAL_OHMS, A1_DC),
    c(142, "Underload OHM OCOMP 100 Ω", SRC_ACAL_OHMS, A1_DC),
    c(143, "Underload OHM OCOMP 1 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(144, "Underload OHM OCOMP 10 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(145, "Underload OHM OCOMP 100 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(146, "Underload OHM OCOMP 1 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(147, "Underload OHM OCOMP 10 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(148, "Underload OHM OCOMP 100 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(149, "Underload OHM OCOMP 1 GΩ", SRC_ACAL_OHMS, A1_DC),
    c(150, "Overload OHM OCOMP 10 Ω", SRC_ACAL_OHMS, A1_DC),
    c(151, "Overload OHM OCOMP 100 Ω", SRC_ACAL_OHMS, A1_DC),
    c(152, "Overload OHM OCOMP 1 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(153, "Overload OHM OCOMP 10 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(154, "Overload OHM OCOMP 100 kΩ", SRC_ACAL_OHMS, A1_DC),
    c(155, "Overload OHM OCOMP 1 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(156, "Overload OHM OCOMP 10 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(157, "Overload OHM OCOMP 100 MΩ", SRC_ACAL_OHMS, A1_DC),
    c(158, "Overload OHM OCOMP 1 GΩ", SRC_ACAL_OHMS, A1_DC),
    c(159, "Underload DCI 100 nA", SRC_ACAL_OHMS, A1_DC),
    c(160, "Underload DCI 1 µA", SRC_ACAL_OHMS, A1_DC),
    c(161, "Underload DCI 10 µA", SRC_ACAL_OHMS, A1_DC),
    c(162, "Underload DCI 100 µA", SRC_ACAL_OHMS, A1_DC),
    c(163, "Underload DCI 1 mA", SRC_ACAL_OHMS, A1_DC),
    c(164, "Underload DCI 10 mA", SRC_ACAL_OHMS, A1_DC),
    c(165, "Underload DCI 100 mA", SRC_ACAL_OHMS, A1_DC),
    c(166, "Underload DCI 1 A", SRC_ACAL_OHMS, A1_DC),
    c(167, "Overload DCI 100 nA", SRC_ACAL_OHMS, A1_DC),
    c(168, "Overload DCI 1 µA", SRC_ACAL_OHMS, A1_DC),
    c(169, "Overload DCI 10 µA", SRC_ACAL_OHMS, A1_DC),
    c(170, "Overload DCI 100 µA", SRC_ACAL_OHMS, A1_DC),
    c(171, "Overload DCI 1 mA", SRC_ACAL_OHMS, A1_DC),
    c(172, "Overload DCI 10 mA", SRC_ACAL_OHMS, A1_DC),
    c(173, "Overload DCI 100 mA", SRC_ACAL_OHMS, A1_DC),
    c(174, "Overload DCI 1 A", SRC_ACAL_OHMS, A1_DC),
    c(175, "ACAL DCV temperature", SRC_ACAL_DCV, A1_OR_A3),
    c(176, "ACAL OHM temperature", SRC_ACAL_OHMS, A1_OR_A3),
    c(177, "ACAL ACV temperature", SRC_ACAL_AC, A2_OR_A3),
    c(178, "AC offset DAC 10 mV", SRC_ACAL_AC, A2_AC),
    c(179, "AC offset DAC 100 mV", SRC_ACAL_AC, A2_AC),
    c(180, "AC offset DAC 1 V", SRC_ACAL_AC, A2_AC),
    c(181, "AC offset DAC 10 V", SRC_ACAL_AC, A2_AC),
    c(182, "AC offset DAC 100 V", SRC_ACAL_AC, A2_AC),
    c(183, "AC offset DAC 1 kV", SRC_ACAL_AC, A2_AC),
    c(184, "ACDC offset DAC 10 mV", SRC_ACAL_AC, A2_AC),
    c(185, "ACDC offset DAC 100 mV", SRC_ACAL_AC, A2_AC),
    c(186, "ACDC offset DAC 1 V", SRC_ACAL_AC, A2_AC),
    c(187, "ACDC offset DAC 10 V", SRC_ACAL_AC, A2_AC),
    c(188, "ACDC offset DAC 100 V", SRC_ACAL_AC, A2_AC),
    c(189, "ACDC offset DAC 1 kV", SRC_ACAL_AC, A2_AC),
    c(190, "ACDCI offset DAC 100 µA", SRC_ACAL_AC, A2_AC),
    c(191, "ACDCI offset DAC 1 mA", SRC_ACAL_AC, A2_AC),
    c(192, "ACDCI offset DAC 10 mA", SRC_ACAL_AC, A2_AC),
    c(193, "ACDCI offset DAC 100 mA", SRC_ACAL_AC, A2_AC),
    c(194, "ACDCI offset DAC 1 A", SRC_ACAL_AC, A2_AC),
    c(195, "Flatness DAC 10 mV", SRC_ACAL_AC, A2_AC),
    c(196, "Flatness DAC 100 mV", SRC_ACAL_AC, A2_AC),
    c(197, "Flatness DAC 1 V", SRC_ACAL_AC, A2_AC),
    c(198, "Flatness DAC 10 V", SRC_ACAL_AC, A2_AC),
    c(199, "Flatness DAC 100 V", SRC_ACAL_AC, A2_AC),
    c(200, "Flatness DAC 1 kV", SRC_ACAL_AC, A2_AC),
    c(201, "Level DAC DC 1.2 V", SRC_ACAL_AC, A2_AC),
    c(202, "Level DAC DC 12 V", SRC_ACAL_AC, A2_AC),
    c(203, "Level DAC AC 1.2 V", SRC_ACAL_AC, A2_AC),
    c(204, "Level DAC AC 12 V", SRC_ACAL_AC, A2_AC),
    c(205, "DCV trigger offset 100 mV", SRC_ACAL_AC, A2_OR_A1),
    c(206, "DCV trigger offset 1 V", SRC_ACAL_AC, A2_OR_A1),
    c(207, "DCV trigger offset 10 V", SRC_ACAL_AC, A2_OR_A1),
    c(208, "DCV trigger offset 100 V", SRC_ACAL_AC, A2_OR_A1),
    c(209, "DCV trigger offset 1000 V", SRC_ACAL_AC, A2_OR_A1),
    c(210, "ACDCV sync offset 10 mV", SRC_ACAL_AC, A2_AC),
    c(211, "ACDCV sync offset 100 mV", SRC_ACAL_AC, A2_AC),
    c(212, "ACDCV sync offset 1 V", SRC_ACAL_AC, A2_AC),
    c(213, "ACDCV sync offset 10 V", SRC_ACAL_AC, A2_AC),
    c(214, "ACDCV sync offset 100 V", SRC_ACAL_AC, A2_AC),
    c(215, "ACDCV sync offset 1 kV", SRC_ACAL_AC, A2_AC),
    c(216, "ACV sync offset 10 mV", SRC_ACAL_AC, A2_AC),
    c(217, "ACV sync offset 100 mV", SRC_ACAL_AC, A2_AC),
    c(218, "ACV sync offset 1 V", SRC_ACAL_AC, A2_AC),
    c(219, "ACV sync offset 10 V", SRC_ACAL_AC, A2_AC),
    c(220, "ACV sync offset 100 V", SRC_ACAL_AC, A2_AC),
    c(221, "ACV sync offset 1 kV", SRC_ACAL_AC, A2_AC),
    c(222, "ACV sync gain 10 mV", SRC_ACAL_AC, A2_AC),
    c(223, "ACV sync gain 100 mV", SRC_ACAL_AC, A2_AC),
    c(224, "ACV sync gain 1 V", SRC_ACAL_AC, A2_AC),
    c(225, "ACV sync gain 10 V", SRC_ACAL_AC, A2_AC),
    c(226, "ACV sync gain 100 V", SRC_ACAL_AC, A2_AC),
    c(227, "ACV sync gain 1 kV", SRC_ACAL_AC, A2_AC),
    c(228, "AB ratio", SRC_ACAL_AC, A2_AC),
    c(229, "Gain ratio", SRC_ACAL_AC, A2_AC),
    c(230, "ACV analog gain 10 mV", SRC_ACAL_AC, A2_AC),
    c(231, "ACV analog gain 100 mV", SRC_ACAL_AC, A2_AC),
    c(232, "ACV analog gain 1 V", SRC_ACAL_AC, A2_AC),
    c(233, "ACV analog gain 10 V", SRC_ACAL_AC, A2_AC),
    c(234, "ACV analog gain 100 V", SRC_ACAL_AC, A2_AC),
    c(235, "ACV analog gain 1 kV", SRC_ACAL_AC, A2_AC),
    c(236, "ACV analog offset 10 mV", SRC_ACAL_AC, A2_AC),
    c(237, "ACV analog offset 100 mV", SRC_ACAL_AC, A2_AC),
    c(238, "ACV analog offset 1 V", SRC_ACAL_AC, A2_AC),
    c(239, "ACV analog offset 10 V", SRC_ACAL_AC, A2_AC),
    c(240, "ACV analog offset 100 V", SRC_ACAL_AC, A2_AC),
    c(241, "ACV analog offset 1 kV", SRC_ACAL_AC, A2_AC),
    c(242, "RMS/DC ratio", SRC_ACAL_AC, A2_AC),
    c(243, "Sampling/DC ratio", SRC_ACAL_AC, A2_AC),
    c(244, "ACI gain", SRC_ACAL_AC, A2_AC),
    c(245, "Frequency gain", SRC_SCAL, A2_OR_A3),
    c(246, "Attenuator high-frequency DAC", SRC_SCAL, A2_AC),
    c(247, "Amplifier high-frequency DAC 10 mV", SRC_SCAL, A2_AC),
    c(248, "Amplifier high-frequency DAC 100 mV", SRC_SCAL, A2_AC),
    c(249, "Amplifier high-frequency DAC 1 V", SRC_SCAL, A2_AC),
    c(250, "Amplifier high-frequency DAC 10 V", SRC_SCAL, A2_AC),
    c(251, "Amplifier high-frequency DAC 100 V", SRC_SCAL, A2_AC),
    c(252, "Amplifier high-frequency DAC 1 kV", SRC_SCAL, A2_AC),
    c(253, "Interpolator", SRC_SCAL, A3_AD),
];

/// Looks up official HP/Agilent/Keysight 3458A calibration constant metadata by `id` (`1..=253`).
pub fn lookup_cal_constant(id: u16) -> Option<&'static Hp3458aCalConstantInfo> {
    if (1..=253).contains(&id) {
        Some(&HP3458A_CAL_CONSTANTS[(id - 1) as usize])
    } else {
        None
    }
}

/// Extracts the calibration constant index (`1..=253`) reported in an HP 3458A error message such as:
/// - `"205:HARDWARE FAILURE -- CAL VALUE OUT OF RANGE 78"`
/// - `"HARDWARE FAILURE -- CAL VALUE OUT OF RANGE: 184"`
/// - `"205:HARDWARE FAILURE -- TEST VALUE OUT OF RANGE 195"`
/// - `"ac offset DAC 10mV invalid cal value: 184"`
///
/// Leading numeric error codes (e.g. `205:`) are ignored; only the constant number following the
/// out-of-range / invalid-cal-value phrase is returned.
pub fn extract_cal_constant_id_from_error(message: &str) -> Option<u16> {
    let lower = message.to_ascii_lowercase();
    let markers = [
        "cal value out of range",
        "test value out of range",
        "invalid cal value",
        "cal constant",
    ];
    for marker in markers {
        if let Some(pos) = lower.find(marker) {
            let tail = &lower[pos + marker.len()..];
            // Find the first contiguous unsigned integer token after the marker.
            let mut started = false;
            let mut digits = String::new();
            for ch in tail.chars() {
                if ch.is_ascii_digit() {
                    started = true;
                    digits.push(ch);
                } else if started {
                    break;
                }
            }
            if let Ok(val) = digits.parse::<u16>() {
                if (1..=253).contains(&val) {
                    return Some(val);
                }
            }
        }
    }
    None
}

/// Appends the human-readable 3458A calibration constant name, range, derivation routine, and
/// probable hardware assembly whenever `raw` contains a `CAL VALUE OUT OF RANGE <id>` (or
/// `TEST VALUE OUT OF RANGE <id>` / `invalid cal value: <id>`) entry with `id` in `1..=253`.
///
/// Returns `raw` unchanged if no known constant number is present or if already annotated.
pub fn annotate_hp3458a_error_with_cal_constant(raw: &str) -> String {
    if raw.contains("[CAL #") {
        return raw.to_string();
    }
    if let Some(id) = extract_cal_constant_id_from_error(raw) {
        if let Some(info) = lookup_cal_constant(id) {
            return format!(
                "{raw} [CAL #{}: {} ({}) — probable assembly: {}]",
                info.id, info.name, info.derived_from, info.probable_assembly
            );
        }
    }
    raw.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cal_constants_table_is_complete_and_contiguous_1_to_253() {
        assert_eq!(HP3458A_CAL_CONSTANTS.len(), 253);
        for expected_id in 1u16..=253u16 {
            let info = lookup_cal_constant(expected_id).expect("constant must exist");
            assert_eq!(info.id, expected_id);
            assert!(!info.name.is_empty());
            assert!(!info.derived_from.is_empty());
            assert!(!info.probable_assembly.is_empty());
        }
        assert!(lookup_cal_constant(0).is_none());
        assert!(lookup_cal_constant(254).is_none());
    }

    #[test]
    fn extracts_and_annotates_cal_value_out_of_range_constant_numbers() {
        assert_eq!(
            extract_cal_constant_id_from_error("205:HARDWARE FAILURE -- CAL VALUE OUT OF RANGE 78"),
            Some(78)
        );
        assert_eq!(
            extract_cal_constant_id_from_error("HARDWARE FAILURE -- TEST VALUE OUT OF RANGE: 195"),
            Some(195)
        );
        assert_eq!(
            extract_cal_constant_id_from_error("ac offset DAC 10mV invalid cal value: 184"),
            Some(184)
        );
        // Must ignore leading error code 205 when no constant number follows.
        assert_eq!(
            extract_cal_constant_id_from_error("205:HARDWARE FAILURE -- CAL VALUE OUT OF RANGE"),
            None
        );

        let annotated = annotate_hp3458a_error_with_cal_constant(
            "205:HARDWARE FAILURE -- CAL VALUE OUT OF RANGE 78",
        );
        assert!(annotated.contains("CAL #78"));
        assert!(annotated.contains("OHM gain 10 kΩ"));
        assert!(annotated.contains("ACAL OHMS"));
        assert!(annotated.contains("A1 (DC Circuitry)"));

        let annotated_ac = annotate_hp3458a_error_with_cal_constant(
            "205:HARDWARE FAILURE -- CAL VALUE OUT OF RANGE 195",
        );
        assert!(annotated_ac.contains("Flatness DAC 10 mV"));
        assert!(annotated_ac.contains("A2 (AC Converter)"));

        let annotated_interp = annotate_hp3458a_error_with_cal_constant(
            "HARDWARE FAILURE -- CAL VALUE OUT OF RANGE 253",
        );
        assert!(annotated_interp.contains("Interpolator"));
        assert!(annotated_interp.contains("A3 (A/D Converter & Inguard Logic)"));
    }
}
