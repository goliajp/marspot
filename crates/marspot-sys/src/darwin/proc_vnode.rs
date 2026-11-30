//! The vnode structs of `<sys/proc_info.h>`: what
//! `proc_pidinfo(PROC_PIDVNODEPATHINFO)` fills, and the path part of
//! what `proc_pidfdinfo` fills.

use crate::{c_char, c_int, gid_t, off_t, uid_t};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fsid_t {
    pub val: [i32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct vinfo_stat {
    pub vst_dev: u32,
    pub vst_mode: u16,
    pub vst_nlink: u16,
    pub vst_ino: u64,
    pub vst_uid: uid_t,
    pub vst_gid: gid_t,
    pub vst_atime: i64,
    pub vst_atimensec: i64,
    pub vst_mtime: i64,
    pub vst_mtimensec: i64,
    pub vst_ctime: i64,
    pub vst_ctimensec: i64,
    pub vst_birthtime: i64,
    pub vst_birthtimensec: i64,
    pub vst_size: off_t,
    pub vst_blocks: i64,
    pub vst_blksize: i32,
    pub vst_flags: u32,
    pub vst_gen: u32,
    pub vst_rdev: u32,
    pub vst_qspare: [i64; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct vnode_info {
    pub vi_stat: vinfo_stat,
    pub vi_type: c_int,
    pub vi_pad: c_int,
    pub vi_fsid: fsid_t,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct vnode_info_path {
    pub vip_vi: vnode_info,
    // `char vip_path[MAXPATHLEN]`, shaped as libc shapes it so the two
    // declarations are the same type
    pub vip_path: [[c_char; 32]; 32],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct proc_vnodepathinfo {
    pub pvi_cdir: vnode_info_path,
    pub pvi_rdir: vnode_info_path,
}
