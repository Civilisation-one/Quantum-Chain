// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {Test} from "forge-std/Test.sol";
import {IAccessControl} from "@openzeppelin/contracts/access/IAccessControl.sol";
import {WrappedTSRQ} from "../src/WrappedTSRQ.sol";

contract WrappedTSRQTest is Test {
    WrappedTSRQ w;
    address admin = makeAddr("admin");
    address bridge = makeAddr("bridge");
    address alice = makeAddr("alice");

    function setUp() public {
        w = new WrappedTSRQ(admin, 3 days, 1_000_000_000e9);
        bytes32 role = w.BRIDGE_ROLE();
        bytes32 pauser = w.PAUSER_ROLE();
        vm.startPrank(admin);
        w.grantRole(role, bridge);
        w.grantRole(pauser, admin);
        vm.stopPrank();
    }

    // Audit W-01: circuit breaker bounds damage from a compromised bridge committee.
    function test_mintRateLimitPerWindow() public {
        vm.prank(admin);
        w.setMintLimit(10e9);
        vm.startPrank(bridge);
        w.bridgeMint(keccak256("a"), alice, 6e9);
        vm.expectRevert(WrappedTSRQ.MintRateLimited.selector);
        w.bridgeMint(keccak256("b"), alice, 5e9);
        w.bridgeMint(keccak256("b"), alice, 4e9);
        vm.warp(block.timestamp + 1 days);
        w.bridgeMint(keccak256("c"), alice, 10e9); // new window
        vm.stopPrank();
        assertEq(w.balanceOf(alice), 20e9);
    }

    function test_setMintLimitOnlyAdmin() public {
        vm.prank(alice);
        vm.expectRevert();
        w.setMintLimit(1);
    }

    // Audit W-02: emergency pause stops minting but never blocks redemption.
    function test_pauseStopsMintButNotRedeem() public {
        vm.prank(bridge);
        w.bridgeMint(keccak256("a"), alice, 5e9);
        vm.prank(admin);
        w.pause();
        vm.prank(bridge);
        vm.expectRevert();
        w.bridgeMint(keccak256("b"), alice, 1);
        vm.prank(alice);
        w.bridgeBurn(5e9, keccak256("tessarq"));
        vm.prank(bridge);
        vm.expectRevert(); // only the admin may unpause
        w.unpause();
        vm.prank(admin);
        w.unpause();
        vm.prank(bridge);
        w.bridgeMint(keccak256("b"), alice, 1);
    }

    function test_zeroChecks() public {
        vm.startPrank(bridge);
        vm.expectRevert(WrappedTSRQ.ZeroAmount.selector);
        w.bridgeMint(keccak256("a"), alice, 0);
        vm.expectRevert(WrappedTSRQ.ZeroRecipient.selector);
        w.bridgeMint(keccak256("a"), address(0), 1);
        vm.stopPrank();
        vm.prank(alice);
        vm.expectRevert(WrappedTSRQ.ZeroAmount.selector);
        w.bridgeBurn(0, keccak256("tessarq"));
    }

    function test_metadata() public view {
        assertEq(w.decimals(), 9);
        assertEq(w.symbol(), "wTSRQ");
        assertEq(w.MAX_SUPPLY(), 1_000_000_000e9);
    }

    function test_mintOncePerLock() public {
        vm.startPrank(bridge);
        w.bridgeMint(keccak256("lock-1"), alice, 5e9);
        vm.expectRevert(abi.encodeWithSelector(WrappedTSRQ.LockAlreadyProcessed.selector, keccak256("lock-1")));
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
        vm.expectRevert(WrappedTSRQ.CapExceeded.selector);
        w.bridgeMint(keccak256("b"), alice, 1);
        vm.stopPrank();
    }

    function test_burnToRedeem() public {
        vm.prank(bridge);
        w.bridgeMint(keccak256("a"), alice, 10e9);
        bytes32 nativeAddr = keccak256("tessarq-address");
        vm.expectEmit(true, true, false, true);
        emit WrappedTSRQ.BridgedOut(alice, nativeAddr, 4e9);
        vm.prank(alice);
        w.bridgeBurn(4e9, nativeAddr);
        assertEq(w.balanceOf(alice), 6e9);
        assertEq(w.totalSupply(), 6e9);
        vm.prank(alice);
        vm.expectRevert(WrappedTSRQ.ZeroRecipient.selector);
        w.bridgeBurn(1, bytes32(0));
    }

    function testFuzz_supplyNeverExceedsCap(uint256 a, uint256 b) public {
        a = bound(a, 1, w.MAX_SUPPLY());
        b = bound(b, 1, type(uint128).max);
        vm.startPrank(bridge);
        w.bridgeMint(keccak256("a"), alice, a);
        if (a + b > w.MAX_SUPPLY()) vm.expectRevert(WrappedTSRQ.CapExceeded.selector);
        w.bridgeMint(keccak256("b"), alice, b);
        vm.stopPrank();
        assertLe(w.totalSupply(), w.MAX_SUPPLY());
    }
}
