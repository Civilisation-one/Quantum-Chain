// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

import {Test} from "forge-std/Test.sol";
import {IdentityRegistry} from "../src/IdentityRegistry.sol";

contract IdentityRegistryTest is Test {
    IdentityRegistry registry;
    address alice = makeAddr("alice");
    address bob = makeAddr("bob");
    bytes32 constant FIRST = keccak256("opaque-random-commitment-1");
    bytes32 constant SECOND = keccak256("opaque-random-commitment-2");

    function setUp() public {
        registry = new IdentityRegistry();
    }

    function test_registerUpdateAndRevoke() public {
        vm.prank(alice);
        registry.register(FIRST);
        assertTrue(registry.isActive(alice, FIRST));
        vm.prank(alice);
        registry.update(SECOND);
        assertFalse(registry.isActive(alice, FIRST));
        assertTrue(registry.isActive(alice, SECOND));
        (bytes32 commitment, uint64 version, bool active) = registry.identities(alice);
        assertEq(commitment, SECOND);
        assertEq(version, 2);
        assertTrue(active);
        vm.prank(alice);
        registry.revoke();
        assertFalse(registry.isActive(alice, SECOND));
        vm.prank(alice);
        vm.expectRevert(IdentityRegistry.NotActive.selector);
        registry.update(FIRST);
    }

    function test_cannotClaimAnotherWalletOrReuseCommitment() public {
        vm.prank(alice);
        registry.register(FIRST);
        vm.prank(bob);
        vm.expectRevert(IdentityRegistry.CommitmentAlreadyUsed.selector);
        registry.register(FIRST);
        vm.prank(alice);
        vm.expectRevert(IdentityRegistry.AlreadyActive.selector);
        registry.register(SECOND);
        assertFalse(registry.isActive(bob, FIRST));
    }

    function test_revokedCommitmentCannotBeReused() public {
        vm.prank(alice);
        registry.register(FIRST);
        vm.prank(alice);
        registry.revoke();
        vm.prank(alice);
        vm.expectRevert(IdentityRegistry.CommitmentAlreadyUsed.selector);
        registry.register(FIRST);
        vm.prank(alice);
        registry.register(SECOND);
        assertTrue(registry.isActive(alice, SECOND));
    }

    function test_rejectsEmptyCommitment() public {
        vm.prank(alice);
        vm.expectRevert(IdentityRegistry.EmptyCommitment.selector);
        registry.register(bytes32(0));
    }
}
