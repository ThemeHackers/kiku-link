//! The HCI commands the controllers know: opcode, place in the bit mask of
//! Read Local Supported Commands, and how the answer begins.

/// How a controller answers a command at first (Core Vol 4 Part E, 4.4)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// Command Complete: it is done
    Complete,
    /// Command Status: it is under way, an event tells the outcome
    Status,
}

#[derive(Debug, Clone, Copy)]
pub struct Info {
    pub opcode: u16,
    /// Octet and bit in the supported commands (Core Vol 4 Part E, 6.27);
    /// None: the mask has no bit for it
    pub bit: Option<(u8, u8)>,
    pub reply: Reply,
}

macro_rules! commands {
    ($($name:ident $opcode:literal $bit:expr, $reply:ident;)*) => {
        $(pub const $name: u16 = $opcode;)*
        pub const ALL: &[Info] = &[$(Info { opcode: $opcode, bit: $bit, reply: Reply::$reply }),*];
    };
}

commands! {
    INQUIRY 0x0401 Some((0, 0)), Status;
    INQUIRY_CANCEL 0x0402 Some((0, 1)), Complete;
    CREATE_CONNECTION 0x0405 Some((0, 4)), Status;
    DISCONNECT 0x0406 Some((0, 5)), Status;
    CREATE_CONNECTION_CANCEL 0x0408 Some((0, 7)), Complete;
    ACCEPT_CONNECTION_REQUEST 0x0409 Some((1, 0)), Status;
    REJECT_CONNECTION_REQUEST 0x040A Some((1, 1)), Status;
    LINK_KEY_REQUEST_REPLY 0x040B Some((1, 2)), Complete;
    LINK_KEY_REQUEST_NEGATIVE_REPLY 0x040C Some((1, 3)), Complete;
    CHANGE_CONNECTION_PACKET_TYPE 0x040F Some((1, 6)), Status;
    AUTHENTICATION_REQUESTED 0x0411 Some((1, 7)), Status;
    SET_CONNECTION_ENCRYPTION 0x0413 Some((2, 0)), Status;
    REMOTE_NAME_REQUEST 0x0419 Some((2, 3)), Status;
    REMOTE_NAME_REQUEST_CANCEL 0x041A Some((2, 4)), Complete;
    READ_REMOTE_SUPPORTED_FEATURES 0x041B Some((2, 5)), Status;
    READ_REMOTE_EXTENDED_FEATURES 0x041C Some((2, 6)), Status;
    READ_REMOTE_VERSION 0x041D Some((2, 7)), Status;
    READ_CLOCK_OFFSET 0x041F Some((3, 0)), Status;
    SETUP_SYNCHRONOUS_CONNECTION 0x0428 Some((16, 3)), Status;
    ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST 0x0429 Some((16, 4)), Status;
    REJECT_SYNCHRONOUS_CONNECTION_REQUEST 0x042A Some((16, 5)), Status;
    IO_CAPABILITY_REQUEST_REPLY 0x042B Some((18, 7)), Complete;
    USER_CONFIRMATION_REQUEST_REPLY 0x042C Some((19, 0)), Complete;
    USER_CONFIRMATION_REQUEST_NEGATIVE_REPLY 0x042D Some((19, 1)), Complete;
    USER_PASSKEY_REQUEST_REPLY 0x042E Some((19, 2)), Complete;
    USER_PASSKEY_REQUEST_NEGATIVE_REPLY 0x042F Some((19, 3)), Complete;
    IO_CAPABILITY_REQUEST_NEGATIVE_REPLY 0x0434 Some((20, 3)), Complete;
    ENHANCED_SETUP_SYNCHRONOUS_CONNECTION 0x043D Some((29, 3)), Status;
    ENHANCED_ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST 0x043E Some((29, 4)), Status;

    SNIFF_MODE 0x0803 Some((4, 2)), Status;
    EXIT_SNIFF_MODE 0x0804 Some((4, 3)), Status;
    QOS_SETUP 0x0807 Some((4, 6)), Status;
    ROLE_DISCOVERY 0x0809 Some((4, 7)), Complete;
    SWITCH_ROLE 0x080B Some((5, 0)), Status;
    READ_LINK_POLICY 0x080C Some((5, 1)), Complete;
    WRITE_LINK_POLICY 0x080D Some((5, 2)), Complete;
    READ_DEFAULT_LINK_POLICY 0x080E Some((5, 3)), Complete;
    WRITE_DEFAULT_LINK_POLICY 0x080F Some((5, 4)), Complete;
    SNIFF_SUBRATING 0x0811 Some((17, 4)), Complete;

    SET_EVENT_MASK 0x0C01 Some((5, 6)), Complete;
    RESET 0x0C03 Some((5, 7)), Complete;
    SET_EVENT_FILTER 0x0C05 Some((6, 0)), Complete;
    FLUSH 0x0C08 Some((6, 1)), Complete;
    WRITE_LOCAL_NAME 0x0C13 Some((7, 0)), Complete;
    READ_LOCAL_NAME 0x0C14 Some((7, 1)), Complete;
    READ_CONNECTION_ACCEPT_TIMEOUT 0x0C15 Some((7, 2)), Complete;
    WRITE_CONNECTION_ACCEPT_TIMEOUT 0x0C16 Some((7, 3)), Complete;
    READ_PAGE_TIMEOUT 0x0C17 Some((7, 4)), Complete;
    WRITE_PAGE_TIMEOUT 0x0C18 Some((7, 5)), Complete;
    READ_SCAN_ENABLE 0x0C19 Some((7, 6)), Complete;
    WRITE_SCAN_ENABLE 0x0C1A Some((7, 7)), Complete;
    READ_PAGE_SCAN_ACTIVITY 0x0C1B Some((8, 0)), Complete;
    WRITE_PAGE_SCAN_ACTIVITY 0x0C1C Some((8, 1)), Complete;
    READ_INQUIRY_SCAN_ACTIVITY 0x0C1D Some((8, 2)), Complete;
    WRITE_INQUIRY_SCAN_ACTIVITY 0x0C1E Some((8, 3)), Complete;
    READ_CLASS_OF_DEVICE 0x0C23 Some((9, 0)), Complete;
    WRITE_CLASS_OF_DEVICE 0x0C24 Some((9, 1)), Complete;
    READ_VOICE_SETTING 0x0C25 Some((9, 2)), Complete;
    WRITE_VOICE_SETTING 0x0C26 Some((9, 3)), Complete;
    READ_AUTOMATIC_FLUSH_TIMEOUT 0x0C27 Some((9, 4)), Complete;
    WRITE_AUTOMATIC_FLUSH_TIMEOUT 0x0C28 Some((9, 5)), Complete;
    READ_TRANSMIT_POWER_LEVEL 0x0C2D Some((10, 2)), Complete;
    READ_SYNCHRONOUS_FLOW_CONTROL_ENABLE 0x0C2E Some((10, 3)), Complete;
    WRITE_SYNCHRONOUS_FLOW_CONTROL_ENABLE 0x0C2F Some((10, 4)), Complete;
    READ_LINK_SUPERVISION_TIMEOUT 0x0C36 Some((11, 0)), Complete;
    WRITE_LINK_SUPERVISION_TIMEOUT 0x0C37 Some((11, 1)), Complete;
    READ_NUMBER_OF_SUPPORTED_IAC 0x0C38 Some((11, 2)), Complete;
    READ_CURRENT_IAC_LAP 0x0C39 Some((11, 3)), Complete;
    WRITE_CURRENT_IAC_LAP 0x0C3A Some((11, 4)), Complete;
    SET_AFH_HOST_CHANNEL_CLASSIFICATION 0x0C3F Some((12, 1)), Complete;
    READ_INQUIRY_SCAN_TYPE 0x0C42 Some((12, 4)), Complete;
    WRITE_INQUIRY_SCAN_TYPE 0x0C43 Some((12, 5)), Complete;
    READ_INQUIRY_MODE 0x0C44 Some((12, 6)), Complete;
    WRITE_INQUIRY_MODE 0x0C45 Some((12, 7)), Complete;
    READ_PAGE_SCAN_TYPE 0x0C46 Some((13, 0)), Complete;
    WRITE_PAGE_SCAN_TYPE 0x0C47 Some((13, 1)), Complete;
    READ_AFH_CHANNEL_ASSESSMENT_MODE 0x0C48 Some((13, 2)), Complete;
    WRITE_AFH_CHANNEL_ASSESSMENT_MODE 0x0C49 Some((13, 3)), Complete;
    READ_EXTENDED_INQUIRY_RESPONSE 0x0C51 Some((17, 0)), Complete;
    WRITE_EXTENDED_INQUIRY_RESPONSE 0x0C52 Some((17, 1)), Complete;
    READ_SIMPLE_PAIRING_MODE 0x0C55 Some((17, 5)), Complete;
    WRITE_SIMPLE_PAIRING_MODE 0x0C56 Some((17, 6)), Complete;
    READ_INQUIRY_RESPONSE_TX_POWER 0x0C58 Some((18, 0)), Complete;
    WRITE_INQUIRY_TX_POWER 0x0C59 Some((18, 1)), Complete;
    SEND_KEYPRESS_NOTIFICATION 0x0C60 Some((20, 2)), Complete;
    SET_EVENT_MASK_PAGE_2 0x0C63 Some((22, 2)), Complete;
    READ_SECURE_CONNECTIONS_HOST_SUPPORT 0x0C79 Some((32, 2)), Complete;
    WRITE_SECURE_CONNECTIONS_HOST_SUPPORT 0x0C7A Some((32, 3)), Complete;

    READ_LE_HOST_SUPPORT 0x0C6C Some((24, 5)), Complete;
    WRITE_LE_HOST_SUPPORT 0x0C6D Some((24, 6)), Complete;

    READ_LOCAL_VERSION 0x1001 Some((14, 3)), Complete;
    READ_LOCAL_SUPPORTED_COMMANDS 0x1002 None, Complete;
    READ_LOCAL_SUPPORTED_FEATURES 0x1003 Some((14, 5)), Complete;
    READ_LOCAL_EXTENDED_FEATURES 0x1004 Some((14, 6)), Complete;
    READ_BUFFER_SIZE 0x1005 Some((14, 7)), Complete;
    READ_BD_ADDR 0x1009 Some((15, 1)), Complete;

    READ_FAILED_CONTACT_COUNTER 0x1401 Some((15, 2)), Complete;
    RESET_FAILED_CONTACT_COUNTER 0x1402 Some((15, 3)), Complete;
    READ_LINK_QUALITY 0x1403 Some((15, 4)), Complete;
    READ_RSSI 0x1405 Some((15, 5)), Complete;
    READ_AFH_CHANNEL_MAP 0x1406 Some((15, 6)), Complete;
    READ_CLOCK 0x1407 Some((15, 7)), Complete;
    READ_ENCRYPTION_KEY_SIZE 0x1408 Some((20, 4)), Complete;

    LE_SET_EVENT_MASK 0x2001 Some((25, 0)), Complete;
    LE_READ_BUFFER_SIZE 0x2002 Some((25, 1)), Complete;
    LE_READ_LOCAL_FEATURES 0x2003 Some((25, 2)), Complete;
    LE_SET_RANDOM_ADDRESS 0x2005 Some((25, 4)), Complete;
    LE_SET_ADVERTISING_PARAMETERS 0x2006 Some((25, 5)), Complete;
    LE_READ_ADVERTISING_TX_POWER 0x2007 Some((25, 6)), Complete;
    LE_SET_ADVERTISING_DATA 0x2008 Some((25, 7)), Complete;
    LE_SET_SCAN_RESPONSE_DATA 0x2009 Some((26, 0)), Complete;
    LE_SET_ADVERTISING_ENABLE 0x200A Some((26, 1)), Complete;
    LE_SET_SCAN_PARAMETERS 0x200B Some((26, 2)), Complete;
    LE_SET_SCAN_ENABLE 0x200C Some((26, 3)), Complete;
    LE_CREATE_CONNECTION 0x200D Some((26, 4)), Status;
    LE_CREATE_CONNECTION_CANCEL 0x200E Some((26, 5)), Complete;
    LE_READ_ACCEPT_LIST_SIZE 0x200F Some((26, 6)), Complete;
    LE_CLEAR_ACCEPT_LIST 0x2010 Some((26, 7)), Complete;
    LE_ADD_TO_ACCEPT_LIST 0x2011 Some((27, 0)), Complete;
    LE_REMOVE_FROM_ACCEPT_LIST 0x2012 Some((27, 1)), Complete;
    LE_CONNECTION_UPDATE 0x2013 Some((27, 2)), Status;
    LE_SET_HOST_CHANNEL_CLASSIFICATION 0x2014 Some((27, 3)), Complete;
    LE_READ_CHANNEL_MAP 0x2015 Some((27, 4)), Complete;
    LE_READ_REMOTE_FEATURES 0x2016 Some((27, 5)), Status;
    LE_ENCRYPT 0x2017 Some((27, 6)), Complete;
    LE_RAND 0x2018 Some((27, 7)), Complete;
    LE_ENABLE_ENCRYPTION 0x2019 Some((28, 0)), Status;
    LE_LONG_TERM_KEY_REPLY 0x201A Some((28, 1)), Complete;
    LE_LONG_TERM_KEY_NEGATIVE_REPLY 0x201B Some((28, 2)), Complete;
    LE_READ_SUPPORTED_STATES 0x201C Some((28, 3)), Complete;
    LE_CONNECTION_PARAMETER_REPLY 0x2020 Some((33, 4)), Complete;
    LE_CONNECTION_PARAMETER_NEGATIVE_REPLY 0x2021 Some((33, 5)), Complete;
    LE_SET_DATA_LENGTH 0x2022 Some((33, 6)), Complete;
    LE_READ_SUGGESTED_DATA_LENGTH 0x2023 Some((33, 7)), Complete;
    LE_WRITE_SUGGESTED_DATA_LENGTH 0x2024 Some((34, 0)), Complete;
    LE_ADD_TO_RESOLVING_LIST 0x2027 Some((34, 3)), Complete;
    LE_REMOVE_FROM_RESOLVING_LIST 0x2028 Some((34, 4)), Complete;
    LE_CLEAR_RESOLVING_LIST 0x2029 Some((34, 5)), Complete;
    LE_READ_RESOLVING_LIST_SIZE 0x202A Some((34, 6)), Complete;
    LE_READ_PEER_RESOLVABLE_ADDRESS 0x202B Some((34, 7)), Complete;
    LE_READ_LOCAL_RESOLVABLE_ADDRESS 0x202C Some((35, 0)), Complete;
    LE_SET_ADDRESS_RESOLUTION_ENABLE 0x202D Some((35, 1)), Complete;
    LE_SET_RESOLVABLE_ADDRESS_TIMEOUT 0x202E Some((35, 2)), Complete;
    LE_READ_MAXIMUM_DATA_LENGTH 0x202F Some((35, 3)), Complete;
    LE_READ_PHY 0x2030 Some((35, 4)), Complete;
    LE_SET_DEFAULT_PHY 0x2031 Some((35, 5)), Complete;
    LE_SET_PHY 0x2032 Some((35, 6)), Status;
    LE_SET_ADVERTISING_SET_RANDOM_ADDRESS 0x2035 Some((36, 1)), Complete;
    LE_SET_EXTENDED_ADVERTISING_PARAMETERS 0x2036 Some((36, 2)), Complete;
    LE_SET_EXTENDED_ADVERTISING_DATA 0x2037 Some((36, 3)), Complete;
    LE_SET_EXTENDED_SCAN_RESPONSE_DATA 0x2038 Some((36, 4)), Complete;
    LE_SET_EXTENDED_ADVERTISING_ENABLE 0x2039 Some((36, 5)), Complete;
    LE_READ_MAXIMUM_ADVERTISING_DATA_LENGTH 0x203A Some((36, 6)), Complete;
    LE_READ_NUMBER_OF_ADVERTISING_SETS 0x203B Some((36, 7)), Complete;
    LE_REMOVE_ADVERTISING_SET 0x203C Some((37, 0)), Complete;
    LE_CLEAR_ADVERTISING_SETS 0x203D Some((37, 1)), Complete;
    LE_SET_PERIODIC_ADVERTISING_PARAMETERS 0x203E Some((37, 2)), Complete;
    LE_SET_PERIODIC_ADVERTISING_DATA 0x203F Some((37, 3)), Complete;
    LE_SET_PERIODIC_ADVERTISING_ENABLE 0x2040 Some((37, 4)), Complete;
    LE_SET_EXTENDED_SCAN_PARAMETERS 0x2041 Some((37, 5)), Complete;
    LE_SET_EXTENDED_SCAN_ENABLE 0x2042 Some((37, 6)), Complete;
    LE_EXTENDED_CREATE_CONNECTION 0x2043 Some((37, 7)), Status;
    LE_PERIODIC_ADVERTISING_CREATE_SYNC 0x2044 Some((38, 0)), Status;
    LE_PERIODIC_ADVERTISING_CREATE_SYNC_CANCEL 0x2045 Some((38, 1)), Complete;
    LE_PERIODIC_ADVERTISING_TERMINATE_SYNC 0x2046 Some((38, 2)), Complete;
    LE_SET_PRIVACY_MODE 0x204E Some((39, 2)), Complete;
    LE_READ_BUFFER_SIZE_V2 0x2060 Some((41, 5)), Complete;
    LE_READ_ISO_TX_SYNC 0x2061 Some((41, 6)), Complete;
    LE_SET_CIG_PARAMETERS 0x2062 Some((41, 7)), Complete;
    LE_SET_CIG_PARAMETERS_TEST 0x2063 Some((42, 0)), Complete;
    LE_CREATE_CIS 0x2064 Some((42, 1)), Status;
    LE_REMOVE_CIG 0x2065 Some((42, 2)), Complete;
    LE_ACCEPT_CIS_REQUEST 0x2066 Some((42, 3)), Status;
    LE_REJECT_CIS_REQUEST 0x2067 Some((42, 4)), Complete;
    LE_CREATE_BIG 0x2068 Some((42, 5)), Status;
    LE_TERMINATE_BIG 0x206A Some((42, 7)), Status;
    LE_BIG_CREATE_SYNC 0x206B Some((43, 0)), Status;
    LE_BIG_TERMINATE_SYNC 0x206C Some((43, 1)), Complete;
    LE_SETUP_ISO_DATA_PATH 0x206E Some((43, 3)), Complete;
    LE_REMOVE_ISO_DATA_PATH 0x206F Some((43, 4)), Complete;
    LE_SET_HOST_FEATURE 0x2074 Some((44, 1)), Complete;
    LE_READ_ISO_LINK_QUALITY 0x2075 Some((44, 2)), Complete;
}

/// Commands of LE, and those that turn it on
pub fn is_le(opcode: u16) -> bool {
    opcode >> 10 == 0x08 || matches!(opcode, READ_LE_HOST_SUPPORT | WRITE_LE_HOST_SUPPORT)
}

/// The commands of SCO and eSCO connections
pub fn is_synchronous(opcode: u16) -> bool {
    matches!(
        opcode,
        SETUP_SYNCHRONOUS_CONNECTION
            | ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST
            | REJECT_SYNCHRONOUS_CONNECTION_REQUEST
            | ENHANCED_SETUP_SYNCHRONOUS_CONNECTION
            | ENHANCED_ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST
            | READ_SYNCHRONOUS_FLOW_CONTROL_ENABLE
            | WRITE_SYNCHRONOUS_FLOW_CONTROL_ENABLE
    )
}

/// The commands isochronous channels came with (version 5.2)
pub fn is_isochronous(opcode: u16) -> bool {
    matches!(opcode, LE_READ_BUFFER_SIZE_V2..=LE_READ_ISO_LINK_QUALITY)
}

/// The commands extended advertising came with (version 5.0)
pub fn is_extended_advertising(opcode: u16) -> bool {
    matches!(opcode, LE_SET_ADVERTISING_SET_RANDOM_ADDRESS..=LE_PERIODIC_ADVERTISING_TERMINATE_SYNC)
}

/// Those they replace. Between two resets, a host uses one kind or the
/// other (Core Vol 4 Part E, 3.1.1).
pub fn is_legacy_advertising(opcode: u16) -> bool {
    matches!(opcode, LE_SET_ADVERTISING_PARAMETERS..=LE_CREATE_CONNECTION)
}

/// What is known of a command
pub fn info(opcode: u16) -> Option<&'static Info> {
    ALL.iter().find(|i| i.opcode == opcode)
}
