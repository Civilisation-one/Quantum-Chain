// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {Test} from "forge-std/Test.sol";
import {IAccessControl} from "@openzeppelin/contracts/access/IAccessControl.sol";
import {WrappedQMC} from "../src/WrappedQMC.sol";

contract WrappedQMCTest is Test {
    WrappedQMC w;
    address admin = makeAddr("admin");
    address bridge = makeAddr("bridge");
    address alice = makeAddr("alice");

    function setUp() public {
        w = new WrappedQMC(admin, 3 days);
        bytes32 role = w.BRIDGE_ROLE();
        vm.prank(admin);
        w.grantRole(role, bridge);
    }

    function test_metadata() public view {
        assertEq(w.decimals(), 9);
        assertEq(w.symbol(), "wQMC");
        assertEq(w.MAX_SUPPLY(), 1_000_000_000e9);
    }

    function test_mintOncePerLock() public {
        vm.startPrank(bridge);
        w.bridgeMint(keccak256("lock-1"), alice, 5e9);
        vm.expectRevert(abi.encodeWithSelector(WrappedQMC.LockAlreadyProcessed.selector, keccak256("lock-1")));
        w.bridgeMint(keccak256("lock-1"), alice, 5e9);
        vm.stopPrank();
        assertEq(w.balanceOf(alice), 5e9);
    }

    function test_onlyBridgeMints() public {
        bytes32 role = w.BRIDGE_ROLE();
        vm.prank(alice);
        vm.expectRevert(abi.encodeWithSelector(IAccessControl.AccessControlUnauthorizedAccount.selector, alice, role));
        w.bridgeMint(keccak256("lock"), alice, 1);
    }

    function test_capCannotBeExceeded() public {
        vm.startPrank(bridge);
        w.bridgeMint(keccak256("a"), alice, w.MAX_SUPPLY());
        vm.expectRevert(WrappedQMC.CapExceeded.selector);
        w.bridgeMint(keccak256("b"), alice, 1);
        vm.stopPrank();
    }

    function test_burnToRedeem() public {
        vm.prank(bridge);
        w.bridgeMint(keccak256("a"), alice, 10e9);
        bytes32 qmcAddr = keccak256("qmc-address");
        vm.expectEmit(true, true, false, true);
        emit WrappedQMC.BridgedOut(alice, qmcAddr, 4e9);
        vm.prank(alice);
        w.bridgeBurn(4e9, qmcAddr);
        assertEq(w.balanceOf(alice), 6e9);
        assertEq(w.totalSupply(), 6e9);
        vm.prank(alice);
        vm.expectRevert(WrappedQMC.ZeroRecipient.selector);
        w.bridgeBurn(1, bytes32(0));
    }

    function testFuzz_supplyNeverExceedsCap(uint256 a, uint256 b) public {
        a = bound(a, 1, w.MAX_SUPPLY());
        b = bound(b, 1, type(uint128).max);
        vm.startPrank(bridge);
        w.bridgeMint(keccak256("a"), alice, a);
        if (a + b > w.MAX_SUPPLY()) vm.expectRevert(WrappedQMC.CapExceeded.selector);
        w.bridgeMint(keccak256("b"), alice, b);
        vm.stopPrank();
        assertLe(w.totalSupply(), w.MAX_SUPPLY());
    }
}
